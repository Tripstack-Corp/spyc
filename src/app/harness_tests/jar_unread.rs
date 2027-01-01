//! Input a program hasn't read as spyc leaves it in its jar (#2613). A jar
//! holds what its program's terminal doesn't take, and drops it as spyc goes:
//! `^d` and `:upgrade` ask first, another spyc is refused, and what a
//! program is still reading is waited for. A terminal that drains for a
//! moment says nothing: a jar fills it again just after.

use super::jar_start::{built_jar, end, eventually, jar_app, land, short_dir, shows, type_into};
use super::*;
use crate::handover_fault::Point;
use crate::mcp_cmd::{McpResponse, ReleaseAnswer};

/// Far past what a terminal holds, in lines unlike each other.
fn long_paste() -> Vec<u8> {
    (0..400_000)
        .flat_map(|n| format!("{n:07}\r").into_bytes())
        .collect()
}

/// A tab whose program reads nothing, its terminal set by `modes`, and that
/// terminal, for the test to look at or to read without waiting.
fn silent_tab(app: &mut App, dir: &std::path::Path, modes: &str) -> std::fs::File {
    use std::os::unix::fs::OpenOptionsExt;
    app.state.session_name = Some("ANISE".into());
    let tty = dir.join("tty");
    let program = format!(
        "sh -c \"stty {modes}; tty > '{}'; printf ready || exit 1; exec tail -f /dev/null\"",
        tty.display()
    );
    assert!(app.open_pane_tab_in(&program, dir));
    land(app);
    shows(app, "ready");
    let path = std::fs::read_to_string(&tty).unwrap();
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(path.trim())
        .unwrap()
}

/// A tab whose program reads nothing, sent a long paste and a terminal full
/// of it unread.
pub(super) fn unreading_tab(app: &mut App, dir: &std::path::Path) {
    let terminal = silent_tab(app, dir, "raw -echo");
    type_into(app, &long_paste());
    let host = &super::jar_start::tabs(app).active().host;
    eventually("the jar has the paste, and the terminal is full", || {
        !host.input_writing() && rustix::io::ioctl_fionread(&terminal).unwrap() >= 1000
    });
}

/// The question the status line asks, or what it says.
fn asked(app: &App) -> String {
    match &app.state.mode {
        Mode::Prompting(p) => p.prefix.clone(),
        Mode::Normal => app.flash_text().unwrap_or_default().to_string(),
    }
}

/// `^d` with a paste its program hasn't read names the tab and asks; only a
/// `y` detaches.
#[test]
fn a_detach_asks_before_it_drops_a_paste_its_program_hasnt_read() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        unreading_tab(&mut app, dir.path());
        let tab = super::jar_start::tabs(&mut app).active_info().shown_label();
        let mut answers = Vec::new();
        for key in ['n', 'y'] {
            app.detach();
            let question = asked(&app);
            let went = app.runtime.handover_state.asked;
            if matches!(app.state.mode, Mode::Prompting(_)) {
                app.handle_leave_confirm_key(KeyEvent::from(KeyCode::Char(key)));
            }
            answers.push((question, went, app.runtime.handover_state.asked));
        }
        end(&mut app);
        let [no, yes] = &answers[..] else {
            unreachable!("two answers")
        };
        assert!(
            no.0.starts_with(&format!("{tab} hasn't read all its input")),
            "the detach didn't name the tab: {:?}",
            no.0
        );
        assert!(!no.1 && !no.2, "it detached before a yes: {no:?}");
        assert!(!yes.1 && yes.2, "a yes didn't detach: {yes:?}");
    });
}

/// `:upgrade` asks too. One asked for from `spyc attach` is refused, since no
/// one need be there to answer, and so is moving the tab or its project; and
/// a quit doesn't promise that `^d` keeps everything.
#[test]
fn an_upgrade_asks_and_a_move_is_refused_for_an_unread_paste() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let old = dir.path().join("old");
        std::fs::write(&old, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&old);
        app.state.session_name = Some("ANISE".into());
        let goes = app.accept_upgrade(1);
        assert!(matches!(goes, McpResponse::Ok { .. }), "premise: {goes:?}");
        app.runtime.upgrade_pending = false;
        unreading_tab(&mut app, dir.path());
        let keeps = app.detach_keeps_everything();
        let answer = app.accept_upgrade(1);
        app.detach_tab("");
        let moved = app.flash_text().unwrap_or_default().to_string();
        app.upgrade();
        let question = asked(&app);
        end(&mut app);
        let unread = "hasn't read all its input";
        let McpResponse::Error { message: refused } = answer else {
            panic!("spyc attach's upgrade went on; {moved:?}, {question:?}, {keeps}");
        };
        assert!(refused.contains(unread), "{refused:?}");
        assert!(
            moved.starts_with("can't detach tab") && moved.contains(unread),
            "{moved:?}"
        );
        assert!(question.contains(unread), "{question:?}");
        assert!(question.contains("upgrade anyway?"), "{question:?}");
        assert!(!keeps, "a quit would promise that a detach keeps it");
    });
}

/// Another spyc's `:attach` is refused for it: no one need be there to ask.
#[test]
fn a_release_is_refused_for_a_paste_its_program_hasnt_read() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        unreading_tab(&mut app, dir.path());
        let (_say, answer) = ReleaseAnswer::new(None);
        let told = app.release_session(answer);
        end(&mut app);
        assert!(
            matches!(&told, McpResponse::Error { message }
                if message.contains("hasn't read all its input")),
            "{told:?}"
        );
    });
}

/// A tab whose program writes what it reads to `got`.
fn reading_tab(app: &mut App, dir: &std::path::Path) -> std::path::PathBuf {
    app.state.session_name = Some("ANISE".into());
    let got = dir.join("got");
    let program = format!(
        "sh -c \"stty raw -echo; printf ready || exit 1; exec cat > '{}'\"",
        got.display()
    );
    assert!(app.open_pane_tab_in(&program, dir));
    land(app);
    shows(app, "ready");
    got
}

/// A program that has read what it was sent is no reason to ask.
#[test]
fn a_detach_asks_nothing_once_the_program_has_read_its_paste() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = reading_tab(&mut app, dir.path());
        let paste = long_paste();
        type_into(&mut app, &paste);
        eventually("the program reads the paste", || {
            std::fs::metadata(&got).is_ok_and(|m| m.len() == paste.len() as u64)
        });
        app.detach();
        let (question, went) = (asked(&app), app.runtime.handover_state.asked);
        end(&mut app);
        assert!(went, "the detach asked: {question:?}");
    });
}

/// The jars let go just after a paste, spyc still sending it and the program
/// still reading: the program reads all of it.
#[test]
fn a_jar_is_let_go_once_its_program_has_read_the_paste_on_its_way() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = reading_tab(&mut app, dir.path());
        let paste = [long_paste(), long_paste()].concat();
        let saved = app
            .save_released(Point::DetachSaved)
            .expect("the session saved as released");
        type_into(&mut app, &paste);
        app.release_jars(saved, Point::DetachReleased);
        // Let go, the jar sends the program nothing more, but what `cat` has
        // read it may still be writing.
        crate::patience::until_seen(
            "the program reads all of the paste",
            std::time::Duration::from_millis(20),
            || std::fs::metadata(&got).is_ok_and(|m| m.len() == paste.len() as u64),
            || {
                format!(
                    "{:?} of {} bytes",
                    std::fs::metadata(&got).map(|m| m.len()),
                    paste.len()
                )
            },
        );
        assert!(std::fs::read(&got).unwrap() == paste, "not as it was typed");
    });
}

/// A tab whose program reads 500 bytes at a time, as a shell does its
/// commands, and adds them to `got`.
fn slow_tab(app: &mut App, dir: &std::path::Path) -> std::path::PathBuf {
    stepping_tab(app, dir, 500, "0.02")
}

/// A tab whose program reads `step` bytes at most, then sleeps `rest` seconds.
fn stepping_tab(app: &mut App, dir: &std::path::Path, step: u32, rest: &str) -> std::path::PathBuf {
    app.state.session_name = Some("ANISE".into());
    let got = dir.join("got");
    let program = crate::test_programs::reads_in_steps_to(&got, step, rest);
    assert!(app.open_pane_tab_in(&crate::test_programs::sh_c(&program), dir));
    land(app);
    shows(app, "READY");
    got
}

fn read_so_far(got: &std::path::Path) -> usize {
    std::fs::metadata(got).map_or(0, |m| usize::try_from(m.len()).unwrap())
}

/// A program that reads in small steps drains its terminal again and again,
/// its jar holding the rest of the paste meanwhile: at every one of many
/// moments the answer is that it hasn't read it all.
#[test]
fn a_detach_asks_at_any_moment_while_a_program_reads_a_paste() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = slow_tab(&mut app, dir.path());
        let paste = &long_paste()[..80_000];
        type_into(&mut app, paste);
        eventually("it reads", || read_so_far(&got) > 0);
        let (mut looks, mut missed) = (0, 0);
        // What is left past here may all be in its terminal.
        while read_so_far(&got) < paste.len() - 20_000 {
            looks += 1;
            missed += u32::from(app.unread_input().is_none());
            std::thread::sleep(std::time::Duration::from_millis(7));
        }
        end(&mut app);
        assert!(looks > 20, "premise: {looks} looks");
        assert_eq!(missed, 0, "of {looks} looks, that many saw nothing unread");
    });
}

/// A terminal found empty isn't a jar that holds nothing: the jar may be about
/// to fill it. Here it is held back until its program has read the terminal
/// empty, and let go on 30 ms into the looks.
#[test]
fn a_detach_asks_as_the_jar_is_about_to_fill_the_terminal() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = slow_tab(&mut app, dir.path());
        type_into(&mut app, &long_paste()[..100_000]);
        let facts = super::jar_start::tabs(&mut app).active().host.jar_facts();
        let jar = Pid::from_raw(i32::try_from(facts.process.unwrap().pid).unwrap()).unwrap();
        let mut answers = Vec::new();
        for _ in 0..3 {
            let before = read_so_far(&got);
            eventually("it reads", || read_so_far(&got) > before);
            kill_process(jar, Signal::STOP).unwrap();
            let mut last = 0;
            eventually("it has read all its terminal held", || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                std::mem::replace(&mut last, read_so_far(&got)) == last
            });
            let on = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                kill_process(jar, Signal::CONT).unwrap();
            });
            answers.push(app.unread_input().is_some());
            on.join().unwrap();
        }
        let read = read_so_far(&got);
        end(&mut app);
        assert!(read < 90_000, "premise: the jar held more, {read} read");
        assert_eq!(answers, [true; 3]);
    });
}

/// The jars are let go only once a program that rests between its reads has
/// read it all, though that takes longer than one that reads nothing is given.
/// The test reads the terminal for it, each time more than a terminal holds,
/// so that its jar must have written meanwhile, however busy the machine is.
#[test]
fn a_slow_reader_is_waited_for_until_it_has_read_it_all() {
    use std::io::{ErrorKind, Read};
    use std::sync::atomic::{AtomicBool, Ordering};
    const STEP: usize = 16 << 10;
    const STEPS: u32 = 30;
    let rest = crate::app::detach::READ_WAIT * 3 / 2 / STEPS;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let mut terminal = silent_tab(&mut app, dir.path(), "raw -echo");
        let paste = &long_paste()[..STEP * STEPS as usize];
        type_into(&mut app, paste);
        let host = &super::jar_start::tabs(&mut app).active().host;
        eventually("the jar has the paste", || !host.input_writing());
        // Locked over each read, so that what is read is always counted.
        let (read, left) = (std::sync::Mutex::new(0), AtomicBool::new(false));
        let mut said = Vec::new();
        let read = std::thread::scope(|s| {
            s.spawn(|| {
                let mut piece = [0; STEP];
                for step in 1..=STEPS as usize {
                    while !left.load(Ordering::Relaxed) {
                        let mut read = read.lock().unwrap();
                        let more = STEP * step - *read;
                        if more == 0 {
                            break;
                        }
                        match terminal.read(&mut piece[..more]) {
                            Ok(n) => *read += n,
                            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                                drop(read);
                                std::thread::sleep(std::time::Duration::from_millis(1));
                            }
                            Err(e) => panic!("the terminal: {e}"),
                        }
                    }
                    std::thread::sleep(rest);
                }
            });
            app.wait_for_reads(&mut said);
            left.store(true, Ordering::Relaxed);
            *read.lock().unwrap()
        });
        end(&mut app);
        let said = String::from_utf8(said).unwrap();
        // The last 128 bytes are in the terminal, and the wait may end there.
        assert!(
            paste.len() - read <= 128,
            "left with {read} of {} bytes read: {said:?}",
            paste.len()
        );
        assert!(!said.contains("hadn't read"), "{said:?}");
    });
}

/// A program that takes all its terminal holds at each read has it full again
/// at every look, its jar filling it at once: a count that doesn't change
/// isn't a program that reads nothing.
#[test]
fn a_reader_whose_terminal_always_looks_full_is_waited_for() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = stepping_tab(&mut app, dir.path(), 4096, "0.2");
        let paste = &long_paste()[..60_000];
        type_into(&mut app, paste);
        eventually("it reads", || read_so_far(&got) > 0);
        let mut said = Vec::new();
        app.wait_for_reads(&mut said);
        let read = read_so_far(&got);
        end(&mut app);
        let said = String::from_utf8(said).unwrap();
        assert!(
            paste.len() - read <= 4096,
            "left with {read} of {} bytes read: {said:?}",
            paste.len()
        );
        assert!(!said.contains("hadn't read"), "{said:?}");
    });
}

/// A jar that isn't running fills no terminal: one its program has read empty
/// meanwhile says nothing of what the jar holds, however long it stays so.
#[test]
fn a_detach_asks_while_a_stopped_jar_holds_a_paste() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = stepping_tab(&mut app, dir.path(), 4096, "0.02");
        let paste = &long_paste()[..800_000];
        type_into(&mut app, paste);
        eventually("the jar has the paste, and it is read", || {
            let host = &super::jar_start::tabs(&mut app).active().host;
            !host.input_writing() && read_so_far(&got) > 0
        });
        let facts = super::jar_start::tabs(&mut app).active().host.jar_facts();
        let jar = Pid::from_raw(i32::try_from(facts.process.unwrap().pid).unwrap()).unwrap();
        kill_process(jar, Signal::STOP).unwrap();
        // Long enough for spyc to look by itself whether it was all read.
        std::thread::sleep(std::time::Duration::from_secs(1));
        let stopped = app.unread_input();
        kill_process(jar, Signal::CONT).unwrap();
        let read = read_so_far(&got);
        end(&mut app);
        assert!(read < paste.len() - 20_000, "premise: {read} read");
        assert!(stopped.is_some(), "{read} read, and nothing is unread");
    });
}

/// A program quicker than its jar has its terminal empty at every look while
/// the paste goes through it: the jar here runs for 2 ms in every 32, and
/// `cat` reads at once what it writes then.
#[test]
fn a_reader_whose_terminal_always_looks_empty_is_waited_for() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = reading_tab(&mut app, dir.path());
        let facts = super::jar_start::tabs(&mut app).active().host.jar_facts();
        let pid = |p: Option<crate::pane::jar::JarProcess>| {
            Pid::from_raw(i32::try_from(p.unwrap().pid).unwrap()).unwrap()
        };
        let (jar, cat) = (pid(facts.process), pid(facts.program()));
        let paste = [long_paste(), long_paste()].concat();
        // Nothing is read until the jar holds it all.
        kill_process(cat, Signal::STOP).unwrap();
        type_into(&mut app, &paste);
        eventually("the jar has the paste", || {
            let host = &super::jar_start::tabs(&mut app).active().host;
            !host.input_writing()
        });
        let ms = std::time::Duration::from_millis;
        kill_process(jar, Signal::STOP).unwrap();
        kill_process(cat, Signal::CONT).unwrap();
        let pulses = std::thread::spawn(move || {
            for _ in 0..40 {
                kill_process(jar, Signal::STOP).unwrap();
                std::thread::sleep(ms(30));
                kill_process(jar, Signal::CONT).unwrap();
                std::thread::sleep(ms(2));
            }
        });
        std::thread::sleep(ms(50));
        let before = read_so_far(&got);
        let mut said = Vec::new();
        app.wait_for_reads(&mut said);
        let read = read_so_far(&got);
        pulses.join().unwrap();
        end(&mut app);
        let said = String::from_utf8(said).unwrap();
        assert!(before < paste.len() / 2, "premise: {before} read already");
        // What `cat` has read it may still be writing.
        assert!(
            paste.len() - read <= 128 << 10,
            "left with {read} of {} bytes read: {said:?}",
            paste.len()
        );
    });
}

/// One that reads nothing is left, and named.
#[test]
fn a_program_left_with_input_unread_is_named() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        unreading_tab(&mut app, dir.path());
        let tab = super::jar_start::tabs(&mut app).active_info().shown_label();
        let mut said = Vec::new();
        app.wait_for_reads(&mut said);
        end(&mut app);
        let said = String::from_utf8(said).unwrap();
        assert!(
            said.contains(&format!("spyc: {tab} hadn't read all its input")),
            "{said:?}"
        );
    });
}

/// The wait has a limit, though the program goes on reading (#2654): here a
/// limit of the test's, shorter than the time it takes to read the paste. Past
/// it the program is left, and named.
#[test]
fn a_program_that_reads_on_is_left_at_the_waits_limit() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let got = stepping_tab(&mut app, dir.path(), 4096, "0.05");
        let tab = super::jar_start::tabs(&mut app).active_info().shown_label();
        let paste = &long_paste()[..400_000];
        type_into(&mut app, paste);
        eventually("it reads", || read_so_far(&got) > 0);
        let mut said = Vec::new();
        let limit = crate::app::detach::READ_WAIT / 4;
        app.wait_for_reads_within(&mut said, limit);
        let read = read_so_far(&got);
        end(&mut app);
        let said = String::from_utf8(said).unwrap();
        assert!(read < paste.len() / 2, "premise: {read} read already");
        assert!(
            said.contains(&format!("spyc: {tab} hadn't read all its input")),
            "{read} read: {said:?}"
        );
    });
}

/// Of a terminal read by the line only whole lines are counted: one short line
/// may be all that shows of a full one, with the rest of a paste in the jar.
#[test]
fn a_detach_asks_for_a_paste_behind_one_short_line() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let terminal = silent_tab(&mut app, dir.path(), "-echo");
        let paste = format!("a line\r{}", "x".repeat(60_000));
        type_into(&mut app, paste.as_bytes());
        let host = &super::jar_start::tabs(&mut app).active().host;
        eventually("the jar has the paste, and the line shows", || {
            !host.input_writing() && rustix::io::ioctl_fionread(&terminal).unwrap() > 0
        });
        let shows = rustix::io::ioctl_fionread(&terminal).unwrap();
        let asks = app.unread_input();
        end(&mut app);
        assert_eq!(shows, 7, "premise: the line is all that is counted");
        assert!(asks.is_some(), "it saw nothing unread");
    });
}

/// Sent no more than its terminal holds, after a long paste it has read, a
/// program that reads nothing is no reason to ask: nothing waits in its jar.
#[test]
fn a_detach_asks_nothing_for_what_a_terminal_holds() {
    use crate::pane::unread::SURE;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (got, paste) = (dir.path().join("got"), &long_paste()[..SURE * 3]);
        let program = format!(
            "sh -c \"stty raw -echo; printf ready || exit 1; head -c {} > '{}'; exec tail -f /dev/null\"",
            paste.len(),
            got.display()
        );
        assert!(app.open_pane_tab_in(&program, dir.path()));
        land(&mut app);
        shows(&mut app, "ready");
        type_into(&mut app, paste);
        eventually("the program reads the paste", || {
            read_so_far(&got) == paste.len()
        });
        let outran = |app: &mut App| {
            let tab = super::jar_start::tabs(app).active();
            tab.host.input_outran_terminal()
        };
        eventually("the paste is known to be read", || !outran(&mut app));
        type_into(&mut app, &paste[..SURE]);
        eventually("the jar has it", || {
            let host = &super::jar_start::tabs(&mut app).active().host;
            !host.input_writing()
        });
        let asks = app.unread_input();
        type_into(&mut app, b"one more");
        eventually("past that it asks", || app.unread_input().is_some());
        end(&mut app);
        assert_eq!(asks, None);
    });
}

/// A tab taken back with its terminal full holds what is typed next in its
/// jar, however little it is.
#[test]
fn a_detach_asks_for_a_line_typed_behind_what_was_there_before() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        unreading_tab(&mut app, dir.path());
        super::jar_start::lapse(&mut app);
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        land(&mut app);
        assert_eq!(app.unread_input(), None, "nothing sent since");
        type_into(&mut app, b"a line\r");
        eventually("it asks", || {
            app.drain_pane_output();
            app.unread_input().is_some()
        });
        end(&mut app);
    });
}

/// The terminal of a program that runs as another user, as one behind `sudo`
/// does, is read as this user's is: taken for unread, every key typed there
/// would be asked about at `^d`, and refuse a move.
#[cfg(target_os = "macos")]
#[test]
fn the_empty_terminal_of_another_users_program_holds_nothing() {
    use crate::proc_group::ANOTHERS;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        silent_tab(&mut app, dir.path(), "raw -echo");
        let host = &super::jar_start::tabs(&mut app).active().host;
        let own = host.input_look();
        ANOTHERS.set(host.process_id());
        let anothers = host.input_look();
        ANOTHERS.set(None);
        end(&mut app);
        assert!(!own.may_hold(), "premise: nothing waits there: {own:?}");
        assert!(!anothers.may_hold(), "{anothers:?}");
    });
}

/// A background task's program is asked about as a tab's is.
#[test]
fn a_detach_names_a_task_that_hasnt_read_its_paste() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        unreading_tab(&mut app, dir.path());
        app.demote_pane_to_task();
        app.detach();
        let question = asked(&app);
        app.handle_leave_confirm_key(KeyEvent::from(KeyCode::Char('n')));
        app.promote_task_to_pane(None);
        end(&mut app);
        assert!(
            question.starts_with("task ") && question.contains("hasn't read all its input"),
            "{question:?}"
        );
    });
}

/// `:detach project` is refused for it.
#[test]
fn a_project_isnt_moved_from_under_an_unread_paste() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (here, other) = (app.state.active, dir.path().join("other"));
        std::fs::create_dir(&other).unwrap();
        app.add_test_project(&other);
        app.make_active(here);
        unreading_tab(&mut app, dir.path());
        app.detach_project("");
        let said = app.flash_text().unwrap_or_default().to_string();
        let open = app.state.open_projects().count();
        end(&mut app);
        assert!(
            said.starts_with("can't detach") && said.contains("hasn't read all its input"),
            "{said:?}"
        );
        assert_eq!(open, 2, "it went");
    });
}
