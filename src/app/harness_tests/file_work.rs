//! A copy still running as spyc's process goes: it runs in that process, not in a
//! jar, so it ends half done. Every way out with someone to ask says so first, and
//! one that another spyc asks for is refused.

use std::path::{Path, PathBuf};

use super::*;
use crate::app::file_ops::FileOp;
use crate::app::inventory_ops::{InventoryOp, YankSource};
use crate::fork_lock::Fork as _;
use crate::mcp_cmd::{McpResponse, ReleaseAnswer};

const SAID: &str = "dest is still running and would be cut short";

/// An app whose copy of `a.txt` to `dest` runs: the one there is a pipe, which it
/// waits for a reader of. What `check` is handed reads it, and sees the copy done.
fn while_copying(check: impl FnOnce(&mut App, &dyn Fn(&mut App))) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let (from, dest) = (dir.join("a.txt"), dir.join("dest"));
        let pipe = dest.join("a.txt");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(&from, "all of it\n").unwrap();
        let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
            .arg(&pipe)
            .fork_status();
        assert!(made.unwrap().success(), "mkfifo");
        let mut app = App::test_app(dir);
        app.state.session_name = Some("ANISE".into());
        app.spawn_file_op(FileOp::Copy {
            paths: vec![from],
            dest,
        });
        let finish = |app: &mut App| {
            assert_eq!(std::fs::read_to_string(&pipe).unwrap(), "all of it\n");
            crate::patience::until(
                "the copy lands",
                std::time::Duration::from_millis(5),
                || app.apply_file_outcomes().0,
            );
        };
        check(&mut app, &finish);
    });
}

fn question(app: &App) -> String {
    match &app.state.mode {
        Mode::Prompting(p) => p.prefix.clone(),
        Mode::Normal => String::new(),
    }
}

fn answer(app: &mut App, key: char) {
    app.handle_leave_confirm_key(KeyEvent::from(KeyCode::Char(key)));
}

fn asks(app: &App, verb: &str) {
    let question = question(app);
    assert!(question.starts_with("the copy to "), "{question:?}");
    assert!(
        question.ends_with(&format!("{SAID} — {verb} anyway? [y/N] ")),
        "{question:?}"
    );
}

/// `spyc attach -d` in another terminal, whose user can't see that a copy runs.
#[test]
fn a_session_isnt_taken_while_a_copy_runs_and_is_after() {
    use crate::mcp_cmd::McpCommand;
    while_copying(|app, finish| {
        app.state.session_id = Some(7);
        let asked = |app: &mut App| {
            let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
            app.execute_mcp_command(McpCommand::Detach { ask })
        };
        let during = asked(app);
        let begun = app.runtime.handover_state.asked;
        finish(app);
        assert!(!begun, "refused and begun");
        assert!(
            matches!(&during, McpResponse::Error { message }
                if message.contains("the copy to ") && message.ends_with(SAID)),
            "{during:?}"
        );
        assert!(matches!(asked(app), McpResponse::Ok { .. }));
    });
}

#[test]
fn a_quit_asks_while_a_copy_runs_and_not_after() {
    while_copying(|app, finish| {
        app.quit_command();
        let asked = question(app);
        let went = app.state.should_quit;
        app.state.mode = Mode::Normal;
        app.request_quit();
        let flash = app.flash_text().unwrap_or_default().to_string();
        finish(app);
        assert!(!went, "`:q` cut the copy short unasked");
        assert!(
            asked.contains(SAID) && asked.contains("quit anyway?"),
            "{asked:?}"
        );
        assert!(
            !asked.contains("^d"),
            "a detach would end it too: {asked:?}"
        );
        assert!(flash.contains(SAID), "{flash:?}");
        app.quit_command();
        assert!(
            app.state.should_quit,
            "asked for nothing: {:?}",
            question(app)
        );
    });
}

#[test]
fn a_detach_that_moves_the_session_asks_while_a_copy_runs() {
    while_copying(|app, finish| {
        app.detach();
        asks(app, "detach");
        answer(app, 'n');
        assert!(!app.runtime.handover_state.asked, "a no detached");
        app.detach();
        answer(app, 'y');
        assert!(app.runtime.handover_state.asked, "a yes didn't detach");
        finish(app);
    });
}

/// In spyc's own jar it only frees the terminal: the copy goes on, and a quit says
/// that a detach would leave it running.
#[test]
fn a_detach_in_spycs_own_jar_asks_nothing() {
    while_copying(|app, finish| {
        let at = app.state.cur().listing.dir.join("ANISE.sock");
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("ANISE", at));
        app.detach();
        assert_eq!(question(app), "");
        assert!(app.runtime.detach_pending);
        app.quit_command();
        assert!(
            question(app).contains("^d twice detaches"),
            "{:?}",
            question(app)
        );
        finish(app);
    });
}

/// `:upgrade` ends the process, in a jar of its own too.
#[test]
fn an_upgrade_asks_while_a_copy_runs() {
    for own_jar in [false, true] {
        while_copying(|app, finish| {
            let dir = app.state.cur().listing.dir.clone();
            app.runtime.started_from = crate::app::detach::BinaryStamp::of(&dir.join("a.txt"));
            app.agree_to_installed();
            if own_jar {
                let at = dir.join("ANISE.sock");
                app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named("ANISE", at));
            }
            app.upgrade();
            asks(app, "upgrade");
            assert!(!app.state.should_quit);
            finish(app);
        });
    }
}

/// No one need be there to answer: `spyc attach`'s upgrade, and another spyc's
/// `:attach`.
#[test]
fn another_spyc_is_refused_while_a_copy_runs() {
    while_copying(|app, finish| {
        let a_file = app.state.cur().listing.dir.join("a.txt");
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&a_file);
        let upgrade = app.accept_upgrade(1);
        let (_say, answer) = ReleaseAnswer::new(None);
        let release = app.release_session(answer);
        finish(app);
        for told in [upgrade, release] {
            assert!(
                matches!(&told, McpResponse::Error { message } if message.contains(SAID)),
                "{told:?}"
            );
        }
    });
}

/// What the session's spyc tells `spyc shutdown` isn't finished.
pub(super) fn told_unfinished(app: &mut App) -> serde_json::Value {
    let told = app.execute_mcp_command(crate::mcp_cmd::McpCommand::UnwrittenArchives);
    let McpResponse::Ok { message } = told else {
        panic!("{told:?}");
    };
    let answer: serde_json::Value = serde_json::from_str(&message).unwrap();
    assert!(
        answer["archives"].is_array(),
        "an older `spyc shutdown` reads this: {answer}"
    );
    answer["unfinished"].clone()
}

/// #2785: `spyc shutdown` asks in another terminal, so it is told of the copy and
/// the open editor, in the words `:q` asks in.
#[test]
fn a_shutdown_is_told_of_a_copy_and_an_open_editor_in_the_words_of_a_quit() {
    use super::detach_at_work::{an_editor, no_editor};
    while_copying(|app, finish| {
        let dir = app.state.cur().listing.dir.clone();
        an_editor(app, &dir, false);
        app.runtime.project_mut().overlay_shows.0 = "notes.txt".into();
        let both = told_unfinished(app);
        app.quit_command();
        let asked = question(app);
        app.state.mode = Mode::Normal;
        no_editor(app);
        let copy = told_unfinished(app);
        finish(app);
        let none = told_unfinished(app);

        let both: Vec<String> = serde_json::from_value(both).expect("a list of what is unfinished");
        assert_eq!(both.len(), 2, "{both:?}");
        assert_eq!(both[0], "notes.txt is still open");
        assert!(
            both[1].starts_with("the copy to ") && both[1].ends_with(SAID),
            "{both:?}"
        );
        for said in &both {
            assert!(asked.contains(said), "`:q` says it otherwise: {asked:?}");
        }
        assert_eq!(copy, serde_json::json!([both[1]]));
        assert_eq!(none, serde_json::json!([]), "nothing is unfinished");
    });
}

const EXTRACTS: &str = "still running and would be cut short";

fn copy_of(member: PathBuf, dest: PathBuf) -> Effect {
    Effect::FileOp(FileOp::Copy {
        paths: vec![member],
        dest,
    })
}

fn yank_of(member: PathBuf, _: PathBuf) -> Effect {
    Effect::Inventory(InventoryOp::Yank {
        sources: vec![YankSource::plain(member)],
    })
}

/// An app with `pkg.zip` open, and an empty folder `dest` beside it.
fn with_an_archive(check: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    crate::state::with_state_root(&state, || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join("pkg.zip");
        std::fs::create_dir(dir.join("dest")).unwrap();
        super::archive::build_zip(&archive);
        let mut app = App::test_app(dir);
        app.state.session_name = Some("ANISE".into());
        super::archive::mount_inline(&mut app, &archive, &state.join("staging"));
        check(&mut app, &archive);
    });
}

/// Start `effect` of a member of `archive` and of `dest`, as the loop does.
fn start(app: &mut App, archive: &Path, effect: fn(PathBuf, PathBuf) -> Effect) {
    let effect = effect(archive.join("README.md"), archive.with_file_name("dest"));
    match app.screen_archive_effect(effect) {
        Some(Effect::FileOp(op)) => app.spawn_file_op(op),
        Some(Effect::Archive(op)) => app.spawn_archive_op(op),
        other => panic!("nothing runs: {other:?}"),
    }
}

/// A copy or a yank out of an archive is that from its first member read on. The
/// archive here is a pipe by then, which its worker waits for a writer of.
#[test]
fn each_way_out_asks_while_an_archive_is_read_for_a_copy_or_a_yank() {
    type Started = fn(PathBuf, PathBuf) -> Effect;
    let started: [(&str, Started); 2] = [("the copy to ", copy_of), ("the yank ", yank_of)];
    for (what, effect) in started {
        with_an_archive(|app, archive| {
            std::fs::remove_file(archive).unwrap();
            let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(archive)
                .fork_status();
            assert!(made.unwrap().success(), "mkfifo");
            let installed = archive.with_file_name("installed");
            std::fs::write(&installed, "").unwrap();
            app.runtime.started_from = crate::app::detach::BinaryStamp::of(&installed);
            app.agree_to_installed();
            start(app, archive, effect);

            let mut asked = Vec::new();
            let ways: [fn(&mut App); 3] = [App::quit_command, App::detach, App::upgrade];
            for way in ways {
                way(app);
                asked.push(question(app));
                app.state.mode = Mode::Normal;
            }
            let went = app.state.should_quit;
            drop(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(archive)
                    .unwrap(),
            );
            crate::patience::until("it ends", std::time::Duration::from_millis(5), || {
                app.apply_file_outcomes();
                app.apply_archive_outcomes();
                !app.runtime.cooking.any()
            });
            assert!(!went, "{what}: cut short unasked");
            for asked in asked {
                assert!(asked.starts_with(what), "{what}: {asked:?}");
                assert!(asked.contains(EXTRACTS), "{what}: {asked:?}");
            }
            app.quit_command();
            assert!(app.state.should_quit, "{what}: {:?}", question(app));
        });
    }
}

/// What a yank needed is out of the archive, and the loop hasn't seen so yet: the
/// yank itself is still to come.
#[test]
fn a_quit_asks_between_a_yanks_extraction_and_its_save() {
    with_an_archive(|app, archive| {
        start(app, archive, yank_of);
        let results = &mut app.runtime.archive_results;
        crate::patience::until("the member", std::time::Duration::from_millis(1), || {
            results.any(|_| true)
        });
        app.quit_command();
        assert!(
            question(app).starts_with("the yank "),
            "{:?}",
            question(app)
        );
        assert!(!app.state.should_quit);
    });
}

/// A pass of the loop, which says whether it asked for a frame.
fn pass(app: &mut App) -> bool {
    super::process_cwd::stay_in_the_crate(app);
    let mut ctx = RunCtx::for_test();
    super::claude_home::tick(app, &mut ctx);
    ctx.draw.is_dirty()
}

/// `key` for the question up, once a frame has shown it.
fn answer_up(app: &mut App, key: char) {
    app.note_frame_drawn(app.runtime.inputs_handled);
    app.runtime.inputs_handled += 1;
    app.handle_key(KeyEvent::from(KeyCode::Char(key))).unwrap();
}

/// The question that `ask` leaves says so once the copy it names has ended
/// (#2811), and says what is still `left` to lose. It stays up: a `y` on its way
/// would reach the list otherwise.
fn follows_the_copy(ask: impl Fn(&mut App), left: &str, verb: &str) {
    while_copying(|app, finish| {
        ask(app);
        pass(app);
        assert!(question(app).contains(SAID), "premise: {:?}", question(app));
        finish(app);
        assert!(pass(app), "no frame asked for");
        let now = format!("{left} — {verb}? [y/N] ");
        assert_eq!(question(app), now);
        pass(app);
        assert_eq!(question(app), now);
        answer_up(app, 'n');
        assert_eq!(question(app), "", "answered");
        assert!(!app.state.should_quit && !app.runtime.upgrade_pending);
    });
}

const NOTHING: &str = "nothing would be lost now";

#[test]
fn a_quits_question_follows_the_copy_it_names() {
    follows_the_copy(App::quit_command, NOTHING, "quit");
}

#[test]
fn a_quits_question_still_names_what_runs_once_the_copy_has_ended() {
    let beside_a_tab = |app: &mut App| {
        let dir = app.state.cur().listing.dir.clone();
        app.open_tab_outside_a_jar("cat", &dir);
        app.quit_command();
    };
    follows_the_copy(beside_a_tab, "1 running process", "quit anyway");
}

#[test]
fn a_detachs_question_follows_the_copy_it_names() {
    follows_the_copy(App::detach, NOTHING, "detach");
}

#[test]
fn an_upgrades_question_follows_the_copy_it_names() {
    let ask = |app: &mut App| {
        let dir = app.state.cur().listing.dir.clone();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&dir.join("a.txt"));
        app.agree_to_installed();
        app.upgrade();
    };
    follows_the_copy(ask, NOTHING, "upgrade");
}

/// A yes typed at the question as it was isn't an answer to what it says now.
#[test]
fn a_question_that_changed_is_answered_only_once_drawn() {
    while_copying(|app, finish| {
        app.quit_command();
        pass(app);
        finish(app);
        pass(app);
        app.runtime.inputs_handled += 1;
        let _ = app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        assert!(!app.state.should_quit, "answered unseen");
        assert_eq!(question(app), format!("{NOTHING} — quit? [y/N] "));
        answer_up(app, 'y');
        assert!(app.state.should_quit);
    });
}
