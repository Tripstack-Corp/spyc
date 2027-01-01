//! Leaving with unwritten archive changes: `^d` in a plain spyc and
//! `:upgrade` drop them, so each asks first, in `:q`'s words and with its
//! default, no.

use super::*;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

/// A named session's app with `pkg.zip` mounted, and, when `edited`, its
/// `README.md` changed in the staging copy by something spyc hears nothing of,
/// as an agent changes it. `check` gets the archive's path.
fn with_mount(edited: bool, check: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir.clone());
        app.state.session_name = Some("ANISE".into());
        mount_inline(&mut app, &archive, &dir.join("staging"));
        app.apply(&Action::Down(1)).unwrap();
        let fx = app.apply(&Action::Take).unwrap();
        settle(&mut app, fx);
        if edited {
            let mount = app.state.mounts.get(&archive).expect("mounted");
            let staged = mount.staging_path(mount.index.get("README.md").unwrap());
            std::fs::write(staged, b"# changed by an agent\n").unwrap();
        }
        check(&mut app, &archive);
    });
}

fn own_jar(app: &mut App, archive: &Path) {
    app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
        "ANISE",
        archive.with_file_name("ANISE.sock"),
    ));
}

/// Another binary than the one installed: `:upgrade` has one to go to, its
/// version looked at already (`detach::upgrade_ask`): the one installed is
/// this test's binary, which can't say it.
fn started_from_an_older_spyc(app: &mut App, archive: &Path) {
    app.runtime.started_from = crate::app::detach::BinaryStamp::of(archive);
    app.agree_to_installed();
}

fn question(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.clone()),
        Mode::Normal => None,
    }
}

fn asks(app: &App, verb: &str) {
    assert_eq!(
        question(app).as_deref(),
        Some(
            format!("1 archive(s) have unwritten changes (:archive write) — {verb} anyway? [y/N] ")
                .as_str()
        ),
        "flash: {:?}",
        app.flash_text()
    );
}

/// A key pressed with what is up now drawn.
fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    app.note_frame_drawn(app.runtime.inputs_handled);
    typed_ahead(app, code, modifiers);
}

/// A key typed before a frame showed what is up now, taken by the loop.
fn typed_ahead(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    app.runtime.inputs_handled += 1;
    app.handle_input(Event::Key(KeyEvent::new(code, modifiers)))
        .unwrap();
}

fn ctrl_d(app: &mut App) {
    press(app, KeyCode::Char('d'), KeyModifiers::CONTROL);
}

#[test]
fn ctrl_d_asks_before_it_drops_an_archives_unwritten_changes() {
    with_mount(true, |app, archive| {
        for stays in [
            KeyCode::Char('n'),
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Char('x'),
        ] {
            ctrl_d(app);
            asks(app, "detach");
            press(app, stays, KeyModifiers::NONE);
            assert_eq!(question(app), None, "{stays:?} left the question up");
            assert!(!app.runtime.handover_state.asked, "{stays:?} detached");
            assert_eq!(app.dirty_mounts(), [archive.to_path_buf()]);
        }
        ctrl_d(app);
        press(app, KeyCode::Char('y'), KeyModifiers::NONE);
        assert_eq!(question(app), None);
        assert!(app.runtime.handover_state.asked, "a yes didn't detach");
    });
}

#[test]
fn the_detach_command_asks_too() {
    with_mount(true, |app, _| {
        app.dispatch_command("detach");
        asks(app, "detach");
        assert!(!app.runtime.handover_state.asked);
    });
}

#[test]
fn ctrl_d_with_nothing_unwritten_asks_nothing() {
    with_mount(false, |app, _| {
        ctrl_d(app);
        ctrl_d(app);
        assert_eq!(question(app), None);
        assert!(app.runtime.handover_state.asked);
    });
}

/// In a jar of its own spyc runs on, the mount with it.
#[test]
fn ctrl_d_in_spycs_own_jar_keeps_the_changes_and_asks_nothing() {
    with_mount(true, |app, archive| {
        own_jar(app, archive);
        ctrl_d(app);
        ctrl_d(app);
        assert_eq!(question(app), None);
        assert!(app.runtime.detach_pending);
    });
}

/// A `^d` that can't go ahead says why, and asks nothing that it wouldn't do.
#[test]
fn a_detach_refused_anyway_asks_nothing() {
    with_mount(true, |app, archive| {
        app.state.session_name = None;
        ctrl_d(app);
        assert_eq!(question(app), None);
        assert!(app.flash_text().unwrap_or_default().contains("no name"));
        started_from_an_older_spyc(app, archive);
        app.upgrade();
        assert_eq!(question(app), None);
        assert!(!app.runtime.handover_state.asked);
    });
}

#[test]
fn an_upgrade_of_a_plain_spyc_asks_once_and_goes_ahead_on_yes() {
    with_mount(true, |app, archive| {
        started_from_an_older_spyc(app, archive);
        app.upgrade();
        asks(app, "upgrade");
        press(app, KeyCode::Char('n'), KeyModifiers::NONE);
        assert!(!app.runtime.upgrade_pending && !app.runtime.handover_state.asked);
        app.upgrade();
        asks(app, "upgrade");
        press(app, KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(std::mem::take(&mut app.runtime.upgrade_pending));
        app.upgrade();
        assert_eq!(question(app), None, "asked twice");
        assert!(app.runtime.handover_state.asked, "a yes didn't upgrade");
        // The yes was that upgrade's: the next one asks again.
        app.runtime.handover_state.asked = false;
        app.agree_to_installed();
        app.upgrade();
        asks(app, "upgrade");
    });
}

/// With the installed spyc older too, each question is asked once: a yes to
/// the older one comes to the unwritten changes, and a yes to those upgrades,
/// the installed spyc not looked at again. After a no, a typed `:upgrade`
/// starts over.
#[test]
fn an_upgrade_to_an_older_spyc_asks_about_it_and_then_about_the_changes() {
    with_mount(true, |app, archive| {
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(archive);
        for answer in ['n', 'y'] {
            app.found_older_install();
            assert!(app.offer_older_upgrade(), "{answer}: not asked");
            press(app, KeyCode::Char('y'), KeyModifiers::NONE);
            assert!(std::mem::take(&mut app.runtime.upgrade_pending));
            app.upgrade();
            asks(app, "upgrade");
            press(app, KeyCode::Char(answer), KeyModifiers::NONE);
            assert_eq!(question(app), None);
            if answer == 'n' {
                crate::app::detach::cmd_upgrade(app, "");
            }
            assert!(std::mem::take(&mut app.runtime.upgrade_pending));
            app.upgrade();
            assert_eq!(question(app), None, "after {answer}");
            assert_eq!(app.runtime.handover_state.asked, answer == 'y');
        }
    });
}

/// `:upgrade` looks at the installed spyc first, so its questions can come up
/// under what is typed to an agent (#2580): a key typed before a frame showed
/// one neither answers it nor closes it.
#[test]
fn an_upgrades_questions_take_no_key_typed_before_they_were_drawn() {
    type Ask = fn(&mut App);
    let asks: [(&str, Ask); 2] = [
        ("older", |app| {
            app.found_older_install();
            assert!(app.offer_older_upgrade());
        }),
        ("unwritten", |app| {
            app.agree_to_installed();
            app.upgrade();
        }),
    ];
    with_mount(true, |app, archive| {
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(archive);
        for (which, ask) in asks {
            ask(app);
            let asked = question(app);
            assert!(asked.is_some(), "{which}: nothing asked");
            for ahead in ['y', 'x'] {
                typed_ahead(app, KeyCode::Char(ahead), KeyModifiers::NONE);
                assert!(
                    !app.runtime.upgrade_pending,
                    "{which}: a key typed ahead answered yes"
                );
                assert_eq!(
                    question(app),
                    asked,
                    "{which}: {ahead:?} typed ahead closed it"
                );
            }
            press(app, KeyCode::Char('y'), KeyModifiers::NONE);
            assert!(
                std::mem::take(&mut app.runtime.upgrade_pending),
                "{which}: a yes once drawn didn't answer"
            );
            drop(std::mem::take(&mut app.runtime.handover_state));
        }
    });
}

/// In its own jar a `^d` keeps the changes, but an upgrade in place runs
/// another binary, which has none of them.
#[test]
fn an_upgrade_in_place_asks_before_anything_is_saved_or_let_go() {
    with_mount(true, |app, archive| {
        own_jar(app, archive);
        started_from_an_older_spyc(app, archive);
        app.upgrade();
        asks(app, "upgrade");
        assert!(!app.state.should_quit && !app.runtime.released);
        press(app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.runtime.upgrade_pending, "Enter upgraded");
        assert_eq!(app.dirty_mounts(), [archive.to_path_buf()]);
    });
}

/// `spyc attach` asks for its upgrade with no terminal on spyc to answer a
/// question, so it is refused, saying why, and attaches at once.
#[test]
fn an_upgrade_spyc_attach_asks_for_is_refused_over_unwritten_changes() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    with_mount(true, |app, archive| {
        own_jar(app, archive);
        started_from_an_older_spyc(app, archive);
        let answer = app.execute_mcp_command(McpCommand::Upgrade { ask: 1 });
        assert!(
            matches!(&answer, McpResponse::Error { message }
                if message.contains("1 archive(s) have unwritten changes (:archive write)")),
            "{answer:?}"
        );
        assert!(!app.runtime.upgrade_pending, "an upgrade was left pending");
        assert_eq!(question(app), None);
    });
}

/// `spyc attach -d` is refused over them too, the archive named: who asks can't
/// see this screen.
#[test]
fn a_session_with_unwritten_changes_isnt_taken_and_the_archive_is_named() {
    use crate::mcp_cmd::{McpCommand, McpResponse};
    with_mount(true, |app, archive| {
        app.state.session_id = Some(7);
        app.state.session_name.get_or_insert_with(|| "ANISE".into());
        let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
        let answer = app.execute_mcp_command(McpCommand::Detach { ask });
        let name = archive.file_name().unwrap().to_string_lossy();
        assert!(
            matches!(&answer, McpResponse::Error { message }
                if message.contains("unwritten changes") && message.ends_with(&format!(": {name}"))),
            "{answer:?}"
        );
        assert!(!app.runtime.handover_state.asked, "refused and begun");
    });
}

/// Below the size a frame is laid out in, `^d` still answers (#1874): the one
/// line there says a question waits, and only a frame that shows the question
/// takes its answer.
#[test]
fn below_the_floor_ctrl_d_says_a_question_waits() {
    use ratatui::{Terminal, backend::TestBackend};
    let notice = |app: &mut App| {
        let mut terminal = Terminal::new(TestBackend::new(60, 2)).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..60).map(|x| buffer[(x, 0)].symbol()).collect::<String>()
    };
    with_mount(true, |app, _| {
        app.handle_resize(60, 2);
        assert_eq!(notice(app).trim_end(), "spyc: window too small");
        ctrl_d(app);
        asks(app, "detach");
        assert_eq!(
            notice(app).trim_end(),
            "spyc: window too small; enlarge it to answer"
        );
        press(app, KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(!app.runtime.handover_state.asked, "answered unseen");
        app.handle_resize(80, 24);
        press(app, KeyCode::Char('y'), KeyModifiers::NONE);
        assert!(app.runtime.handover_state.asked);
    });
}

/// A prompt already open, which only a terminal below the floor lets a `^d`
/// past, isn't replaced: the detach is refused and says why.
#[test]
fn a_prompt_already_open_stays() {
    with_mount(true, |app, _| {
        app.state.mode = Mode::Prompting(Prompt::simple(PromptKind::LuaRunaway, "keep waiting?"));
        app.handle_resize(60, 2);
        ctrl_d(app);
        assert_eq!(question(app).as_deref(), Some("keep waiting?"));
        assert!(!app.runtime.handover_state.asked, "dropped unasked");
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("can't detach") && flash.contains("unwritten changes"),
            "{flash}"
        );
    });
}

/// `:attach project` and `:attach tab` in another spyc ask for the whole
/// session (`spyc/release`), whose archives can't come along, and nobody here
/// need be at a terminal: refused, saying why, and nothing let go.
#[test]
fn another_spycs_attach_is_refused_over_unwritten_changes() {
    use crate::mcp_cmd::{McpCommand, McpResponse, ReleaseAnswer};
    let release = || McpCommand::Release {
        answer: ReleaseAnswer::written(),
    };
    with_mount(true, |app, archive| {
        own_jar(app, archive);
        let answer = app.execute_mcp_command(release());
        assert!(
            matches!(&answer, McpResponse::Error { message }
                if message.contains("1 archive(s) have unwritten changes (:archive write)")
                    && message.contains("so it stays")),
            "{answer:?}"
        );
        assert!(!app.runtime.released && !app.state.should_quit, "let go");
        assert_eq!(question(app), None);
        assert_eq!(app.dirty_mounts(), [archive.to_path_buf()]);
    });
    with_mount(false, |app, archive| {
        own_jar(app, archive);
        let answer = app.execute_mcp_command(release());
        assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
    });
}

/// With a paste its program hasn't read too, the question says both.
#[test]
fn ctrl_d_asks_about_the_changes_and_an_unread_paste_at_once() {
    use super::super::jar_start::{built_jar, end, jars_in, short_dir};
    let dir = short_dir();
    with_mount(true, |app, _| {
        jars_in(app, dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        super::super::jar_unread::unreading_tab(app, dir.path());
        app.detach();
        let question = question(app).unwrap_or_default();
        end(app);
        assert!(
            question.starts_with("1 archive(s) have unwritten changes (:archive write); ")
                && question.contains("hasn't read all its input and may lose it"),
            "{question:?}"
        );
    });
}
