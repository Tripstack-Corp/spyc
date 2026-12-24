//! Input a program hasn't read as spyc leaves it in its jar (#2613). A jar
//! holds what its program's terminal doesn't take, and drops it as spyc goes:
//! `^d` and `:upgrade` ask first, another spyc is refused, and what a
//! program is still reading is waited for.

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

/// A tab whose program reads nothing, sent a long paste and a terminal full
/// of it unread.
fn unreading_tab(app: &mut App, dir: &std::path::Path) {
    app.state.session_name = Some("ANISE".into());
    let tty = dir.join("tty");
    let program = format!(
        "sh -c \"stty raw -echo; tty > '{}'; printf ready || exit 1; exec sleep 600\"",
        tty.display()
    );
    assert!(app.open_pane_tab_in(&program, dir));
    land(app);
    shows(app, "ready");
    let path = std::fs::read_to_string(&tty).unwrap();
    let terminal = std::fs::File::open(path.trim()).unwrap();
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
        let goes = app.accept_upgrade();
        assert!(matches!(goes, McpResponse::Ok { .. }), "premise: {goes:?}");
        app.runtime.upgrade_pending = false;
        unreading_tab(&mut app, dir.path());
        let keeps = app.detach_keeps_everything();
        let answer = app.accept_upgrade();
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
