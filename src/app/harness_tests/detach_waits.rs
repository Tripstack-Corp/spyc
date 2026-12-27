//! #2414: `^d`, `:upgrade` and another spyc's request that this one let its
//! session go wait for the tabs still starting, then go on by themselves; what
//! gives the wait up, what it takes in meanwhile and how it ends. Each jar is
//! held on a file, never by timing, and the wait's end is told to the step.

use super::jar_start::{built_jar, end, eventually, jar_app, land, short_dir, tabs};
use super::*;
use crate::mcp_cmd::{McpCommand, McpResponse, ReleaseAnswer};
use crate::pane::jar::place::HOLD;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// A `spyc-jar` that runs `jar` once `dir/name` exists.
pub(super) fn gate(dir: &Path, name: &str, jar: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(format!("{name}-jar"));
    let body = crate::test_programs::gated_jar(None, &dir.join(name), jar);
    crate::fork_lock::write_file(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Open gate `name`.
pub(super) fn open(dir: &Path, name: &str) {
    std::fs::write(dir.join(name), "").unwrap();
}

/// Start the tabs opened from now on with `binary`.
pub(super) fn jars_by(app: &mut App, binary: PathBuf) {
    app.runtime.jar_place.as_mut().unwrap().binary = binary;
}

/// A plain spyc with a tab whose jar waits for gate `a`.
pub(super) fn with_a_starting_tab(test: impl FnOnce(&mut App, &Path)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), gate(dir.path(), "a", &built_jar()), HOLD);
        app.state.session_name = Some("ANISE".into());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        assert!(tabs(&mut app).active().starting(), "premise: it starts");
        test(&mut app, dir.path());
    });
}

/// End every tab in view.
pub(super) fn end_all(app: &mut App) {
    for entry in tabs(app).tabs_mut() {
        entry
            .pane
            .shutdown_reporting(Duration::from_millis(500), || {});
    }
}

/// The loop's step, just before the wait's end when one waits.
pub(super) fn settle(app: &mut App) {
    let before = |end: Instant| end.checked_sub(Duration::from_millis(1)).unwrap();
    let now = app.start_wait_end().map_or_else(Instant::now, before);
    app.settle_start_wait(now, &mut RunCtx::for_test());
}

/// The loop's step at the wait's end.
pub(super) fn settle_at_end(app: &mut App) {
    let end = app.start_wait_end().expect("something waits");
    app.settle_start_wait(end, &mut RunCtx::for_test());
}

pub(super) fn asked(app: &App) -> bool {
    app.runtime.handover_state.asked
}

pub(super) fn notice(app: &App) -> String {
    app.start_wait_notice().unwrap_or_default()
}

pub(super) fn flash(app: &App) -> String {
    app.flash_text().unwrap_or_default().to_owned()
}

pub(super) fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

pub(super) fn focus_pane(app: &mut App, pane: bool) {
    app.state.active_project_mut().focus = if pane {
        state::Focus::Pane
    } else {
        state::Focus::FileList
    };
}

pub(super) const ESC: KeyEvent = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);

/// `^d` says what it waits for, asks nothing of the loop before the tab has
/// landed, takes a second `^d` for nothing new, and goes on by itself.
#[test]
fn a_detach_waits_for_a_starting_tab_and_goes_on_by_itself() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        assert!(!asked(app), "it went without the tab");
        assert!(
            notice(app).starts_with("detach (Esc stops): waiting for the tab ")
                && notice(app).ends_with("jar to start"),
            "{:?}",
            notice(app)
        );
        let said = (notice(app), flash(app));
        app.detach();
        settle(app);
        assert_eq!((notice(app), flash(app)), said, "a second ^d did something");
        assert!(!asked(app));
        open(dir, "a");
        land(app);
        settle(app);
        end(app);
        assert!(asked(app), "it didn't go on: {:?}", flash(app));
        assert_eq!(notice(app), "", "the row still says it waits");
    });
}

/// A plain spyc's `:upgrade` waits the same, then asks the loop for itself.
/// Typed during a `^d`'s wait it takes its place.
#[test]
fn an_upgrade_waits_for_a_starting_tab_and_goes_on_by_itself() {
    with_a_starting_tab(|app, dir| {
        let older = dir.join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        app.detach();
        app.upgrade();
        assert!(notice(app).starts_with("upgrade (Esc"), "{}", notice(app));
        assert!(!asked(app) && !app.runtime.upgrade_pending);
        open(dir, "a");
        land(app);
        settle(app);
        end(app);
        assert!(app.runtime.upgrade_pending, "{:?}", flash(app));
        assert!(!asked(app), "the ^d went on too");
    });
}

/// `Esc` and `^c` give the wait up, from the list and from the pane, and
/// nothing goes on once the tab has started. With no wait they are the
/// user's.
#[test]
fn esc_and_ctrl_c_give_the_wait_up() {
    for key in [ESC, ctrl('c')] {
        for in_pane in [false, true] {
            with_a_starting_tab(|app, dir| {
                focus_pane(app, in_pane);
                assert!(!app.input_held_for_handover(Some(&key)), "none waits");
                app.detach();
                assert!(!app.input_held_for_handover(Some(&super::key('j'))));
                assert!(app.input_held_for_handover(Some(&key)), "{key:?}");
                assert_eq!(flash(app), "detach: stopped waiting; spyc stays");
                assert_eq!(notice(app), "");
                assert!(!app.input_held_for_handover(Some(&key)), "taken twice");
                open(dir, "a");
                land(app);
                settle(app);
                end(app);
                assert!(!asked(app), "it went on after {key:?}");
            });
        }
    }
}

/// A prompt keeps its `Esc`, and a question that came up meanwhile is answered
/// before the wait goes on.
#[test]
fn an_open_prompt_keeps_its_esc_and_is_answered_first() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        app.state.mode = Mode::Prompting(Prompt::shell(PromptKind::Command, ":"));
        assert!(!app.gives_up_start_wait(&ESC), "its Esc went");
        open(dir, "a");
        land(app);
        settle(app);
        assert!(!asked(app), "it went on over the prompt");
        app.state.mode = Mode::Normal;
        settle(app);
        end(app);
        assert!(asked(app), "it didn't go on: {:?}", flash(app));
    });
}

/// A tab opened, and one restarted, while `^d` waits are waited for too.
#[test]
fn a_tab_opened_or_restarted_during_the_wait_is_waited_for() {
    for restarted in [false, true] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let dir = dir.path();
            let mut app = jar_app(dir, built_jar(), HOLD);
            let app = &mut app;
            app.state.session_name = Some("ANISE".into());
            assert!(app.open_pane_tab_in("cat", dir));
            land(app);
            jars_by(app, gate(dir, "a", &built_jar()));
            assert!(app.open_pane_tab_in("cat", dir));
            app.detach();
            jars_by(app, gate(dir, "b", &built_jar()));
            if restarted {
                app.restart_tab_now(0);
            } else {
                assert!(app.open_pane_tab_in("cat", dir));
            }
            open(dir, "a");
            land(app);
            settle(app);
            assert!(!asked(app), "it went without the later tab");
            assert!(notice(app).starts_with("detach (Esc"), "{}", notice(app));
            open(dir, "b");
            land(app);
            settle(app);
            end_all(app);
            assert!(asked(app), "it didn't go on: {:?}", flash(app));
        });
    }
}

/// A tab closed while `^d` waits for it is waited for no more once its start
/// has ended, which its closing has it do.
#[test]
fn a_tab_closed_during_the_wait_ends_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), HOLD);
        app.state.session_name = Some("ANISE".into());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        land(&mut app);
        jars_by(&mut app, gate(dir.path(), "a", &built_jar()));
        assert!(app.open_pane_tab_in("cat", dir.path()));
        app.detach();
        settle(&mut app);
        assert!(!asked(&app));
        app.close_active_tab_now();
        settle(&mut app);
        let went = asked(&app);
        eventually("the closed tab's start to end and the ^d to go", || {
            app.apply_pane_starts();
            settle(&mut app);
            asked(&app)
        });
        let left = app.runtime.pane_starts.awaited();
        end(&mut app);
        assert!(!went, "it went with the closed tab's start going");
        assert_eq!(left, 0);
    });
}

/// A tab starting in a project out of view is waited for.
#[test]
fn a_tab_starting_in_a_project_out_of_view_is_waited_for() {
    with_a_starting_tab(|app, dir| {
        let x = app.state.active;
        let home = dir.join("yproj");
        std::fs::create_dir_all(&home).unwrap();
        let y = app.add_test_project(&home);
        app.make_active(y);
        app.detach();
        settle(app);
        assert!(!asked(app), "it went without the other project's tab");
        assert_ne!(notice(app), "");
        open(dir, "a");
        land(app);
        settle(app);
        let went = asked(app);
        app.make_active(x);
        end(app);
        assert!(went, "it didn't go on: {:?}", flash(app));
    });
}

/// A start that fails ends the wait for its tab: once the tab reads as ended
/// the session goes, that tab in it as it would have been, and `^d` is never
/// refused for the moment between.
#[test]
fn a_start_that_fails_during_the_wait_ends_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let binary = gate(dir.path(), "a", Path::new("/usr/bin/false"));
        let mut app = jar_app(dir.path(), binary, HOLD);
        app.state.session_name = Some("ANISE".into());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        app.detach();
        open(dir.path(), "a");
        land(&mut app);
        settle(&mut app);
        assert!(
            !flash(&app).contains("can't detach"),
            "refused for a tab that has ended: {:?}",
            flash(&app)
        );
        app.state.mode = Mode::Normal;
        eventually("the detach to go on", || {
            app.drain_pane_output();
            settle(&mut app);
            asked(&app)
        });
        assert!(
            tabs(&mut app).active().is_closed(),
            "it went before its end"
        );
        assert_eq!(
            app.build_manifest().projects[0].tabs.len(),
            1,
            "the tab is lost"
        );
    });
}

/// A start that never answers holds `^d` no longer than the wait's end: spyc
/// stays, says so, and may be asked again.
#[test]
fn the_wait_has_an_end_and_spyc_stays() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        settle(app);
        assert_ne!(notice(app), "", "it ended early");
        settle_at_end(app);
        assert!(
            flash(app).starts_with("detach: waited 60 s for the tab ")
                && flash(app).ends_with("spyc stays: close it, then ^d"),
            "{:?}",
            flash(app)
        );
        assert_eq!(notice(app), "");
        let went = asked(app);
        app.detach();
        assert_ne!(notice(app), "", "asked again, it doesn't wait");
        open(dir, "a");
        land(app);
        end(app);
        assert!(!went, "the clock let the session go");
    });
}

/// What runs outside a jar is refused at once: no wait changes it.
#[test]
fn a_tab_outside_a_jar_is_refused_without_a_wait() {
    with_a_starting_tab(|app, dir| {
        app.state.active_project_mut().config.pane.jars = false;
        assert!(app.open_pane_tab_in("cat", dir));
        app.detach();
        let (said, row) = (flash(app), notice(app));
        open(dir, "a");
        land(app);
        end_all(app);
        assert!(said.contains("can't detach") && said.contains("outside a jar"));
        assert_eq!(row, "", "it waits");
    });
}

/// The session in its own jar, a tab starting, and another spyc's request to
/// let it go, as its socket sends it.
pub(super) fn with_a_release_asked(test: impl FnOnce(&mut App, &Path, &Receiver<McpResponse>)) {
    with_a_starting_tab(|app, dir| {
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            dir.join("ANISE.sock"),
        ));
        let (tx, rx) = channel();
        let answer = ReleaseAnswer::written();
        app.serve_mcp(McpCommand::Release { answer }, tx);
        settle(app);
        assert_eq!(rx.try_recv().unwrap_err(), TryRecvError::Empty);
        assert!(notice(app).starts_with("another spyc's :attach (Esc"));
        test(app, dir, &rx);
        assert_eq!(notice(app), "");
    });
}

/// It is answered once the tab has started, and the session let go.
#[test]
fn another_spycs_request_waits_and_is_then_granted() {
    with_a_release_asked(|app, dir, rx| {
        open(dir, "a");
        land(app);
        settle(app);
        end(app);
        let answer = rx.try_recv();
        assert!(matches!(answer, Ok(McpResponse::Ok { .. })), "{answer:?}");
        assert!(app.runtime.released, "it wasn't let go");
    });
}

/// At the end of its wait, given up, or at a quit, it is refused and the
/// session is kept.
#[test]
fn another_spycs_request_is_refused_at_its_end_at_esc_and_at_a_quit() {
    /// What the refusal says, and what brings it.
    type Ending = (&'static str, fn(&mut App));
    let ends: [Ending; 3] = [
        ("starting", settle_at_end),
        ("its user kept it", |app| {
            focus_pane(app, true);
            assert!(!app.input_held_for_handover(Some(&ESC)), "the pane's Esc");
            focus_pane(app, false);
            assert!(app.input_held_for_handover(Some(&ESC)));
        }),
        ("leaving", App::refuse_held_requests),
    ];
    for (why, ended) in ends {
        with_a_release_asked(|app, dir, rx| {
            ended(app);
            let answer = rx.try_recv();
            open(dir, "a");
            land(app);
            end(app);
            assert!(
                matches!(&answer, Ok(McpResponse::Error { message }) if message.contains(why)),
                "{why}: {answer:?}"
            );
            assert!(!app.runtime.released, "it was let go");
        });
    }
}

/// A tab opened between the wait's end and the loop's next look at the `^d`,
/// as a key read in between does, is waited for: nothing is handed over.
#[test]
fn a_tab_opened_as_the_wait_ends_is_waited_for() {
    with_a_starting_tab(|app, dir| {
        app.detach();
        open(dir, "a");
        land(app);
        settle(app);
        assert!(asked(app), "premise: it goes on");
        jars_by(app, gate(dir, "b", &built_jar()));
        assert!(app.open_pane_tab_in("cat", dir));
        assert!(app.settle_asked_handover(), "premise: it was asked");
        let (held, row) = (app.runtime.handover_state.held(), notice(app));
        open(dir, "b");
        land(app);
        settle(app);
        let went = asked(app);
        end_all(app);
        assert!(!held, "handed over with a tab starting");
        assert!(row.starts_with("detach (Esc"), "{row:?}");
        assert!(went, "it didn't go on: {:?}", flash(app));
    });
}

/// What `spyc attach -d` from another terminal is told, refused at once.
fn take_over(app: &mut App) -> String {
    app.state.session_id = Some(7);
    let (ask, _outcome) = crate::mcp::DetachAsk::of(7, 1);
    match app.execute_mcp_command(McpCommand::Detach { ask }) {
        McpResponse::Error { message } => message,
        McpResponse::Ok { message } => panic!("it agreed: {message}"),
    }
}

/// A key here calls off the `^d` or `:upgrade` a wait began, and would call
/// off a take-over begun beside it, its asker told yes. So that one is refused
/// from the wait's start on, its tab landed or not.
#[test]
fn a_take_over_is_refused_while_the_users_own_wait_is_on() {
    for (leaves, key) in [
        (App::detach as fn(&mut App), "^d"),
        (App::upgrade, ":upgrade"),
    ] {
        with_a_starting_tab(|app, dir| {
            let older = dir.join("older");
            std::fs::write(&older, "").unwrap();
            app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
            leaves(app);
            let waits = take_over(app);
            open(dir, "a");
            land(app);
            let landed = take_over(app);
            settle(app);
            let began = asked(app) || app.runtime.upgrade_pending;
            let goes = take_over(app);
            assert!(!app.input_held_for_handover(Some(&super::key('j'))));
            end(app);
            let why = format!("its user's own {key} is under way");
            assert_eq!([&waits, &landed], [&why, &why]);
            assert!(began, "premise: the wait's end began it");
            assert!(goes == why || goes == "it is detaching already", "{goes}");
            assert!(
                !asked(app) && !app.runtime.upgrade_pending,
                "{key} went on over a key"
            );
        });
    }
}

/// A take-over agreed to, and a tab opened before the loop looks at it: it
/// waits for nothing, and whoever asked is told why spyc stays.
#[test]
fn a_take_over_that_meets_a_starting_tab_is_told_no() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let dir = dir.path();
        let mut app = jar_app(dir, built_jar(), HOLD);
        let app = &mut app;
        app.state.session_name = Some("ANISE".into());
        app.state.session_id = Some(7);
        assert!(app.open_pane_tab_in("cat", dir));
        land(app);
        let (ask, outcome) = crate::mcp::DetachAsk::of(7, 1);
        let answer = app.execute_mcp_command(McpCommand::Detach { ask });
        jars_by(app, gate(dir, "a", &built_jar()));
        assert!(app.open_pane_tab_in("cat", dir));
        let looked = app.settle_asked_handover();
        let (told, row) = (outcome.try_recv(), notice(app));
        let held = app.runtime.handover_state.held();
        open(dir, "a");
        land(app);
        settle(app);
        end_all(app);
        assert!(matches!(answer, McpResponse::Ok { .. }), "{answer:?}");
        assert!(looked && !held, "handed over with a tab starting");
        assert!(
            matches!(&told, Ok(Err(why)) if why.contains("still starting")),
            "{told:?}"
        );
        assert!(row.is_empty() && !asked(app), "it began a wait: {row:?}");
    });
}

/// `spyc attach`'s upgrade beside the user's own, which waits or has just
/// begun: refused, saying so, and not held for the start.
#[test]
fn an_upgrade_asked_for_beside_the_users_own_is_refused() {
    with_a_starting_tab(|app, dir| {
        let older = dir.join("older");
        std::fs::write(&older, "").unwrap();
        app.runtime.started_from = crate::app::detach::BinaryStamp::of(&older);
        app.upgrade();
        let ask = |app: &mut App| {
            let (tx, _rx) = channel();
            let (command, _) = app
                .hold_for_starts(McpCommand::Upgrade { ask: 1 }, tx)
                .expect("it was held");
            app.execute_mcp_command(command)
        };
        let waits = ask(app);
        open(dir, "a");
        land(app);
        settle(app);
        assert!(app.runtime.upgrade_pending, "premise: it goes on");
        let goes = ask(app);
        end(app);
        for answer in [waits, goes] {
            assert!(
                matches!(&answer, McpResponse::Error { message }
                    if message == "upgrade: its user's own :upgrade is under way"),
                "{answer:?}"
            );
        }
    });
}

/// What the screen shows.
fn drawn(app: &mut App) -> String {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    (terminal.backend().buffer().content().iter())
        .map(ratatui::buffer::Cell::symbol)
        .collect()
}

/// What is said during the wait, a quit's warning say, shows beside it.
#[test]
fn a_warning_during_the_wait_is_shown() {
    with_a_starting_tab(|app, dir| {
        app.state.flash_info("said before");
        app.detach();
        let first = drawn(app);
        app.state.flash_info("press again to quit");
        let then = drawn(app);
        open(dir, "a");
        land(app);
        end(app);
        assert!(!first.contains("said before"), "{first}");
        assert!(first.contains("detach (Esc stops)"), "{first}");
        assert!(then.contains("press again to quit"), "{then}");
        assert!(then.contains("detach (Esc stops)"), "{then}");
    });
}

/// A request held for a start isn't granted while a `:detach`'s
/// session jar starts, as one that came then is refused (`MID_HANDOVER`).
#[test]
fn a_held_request_is_not_granted_while_a_project_moves_out() {
    with_a_release_asked(|app, dir, rx| {
        app.runtime.handover_state.moving = true;
        open(dir, "a");
        land(app);
        settle(app);
        let answer = rx.try_recv();
        assert!(
            !app.runtime.released && !app.state.should_quit,
            "the session was let go while a project of it moves out: {answer:?}"
        );
        assert!(
            matches!(answer, Ok(crate::mcp_cmd::McpResponse::Error { .. })),
            "{answer:?}"
        );
        app.runtime.handover_state.moving = false;
    });
}

/// A start that fails in a project out of view ends the wait too.
#[test]
fn a_start_that_fails_out_of_view_ends_the_wait() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let binary = gate(dir.path(), "a", Path::new("/usr/bin/false"));
        let mut app = jar_app(dir.path(), binary, HOLD);
        app.state.session_name = Some("ANISE".into());
        assert!(app.open_pane_tab_in("cat", dir.path()));
        let home = dir.path().join("yproj");
        std::fs::create_dir_all(&home).unwrap();
        let y = app.add_test_project(&home);
        app.make_active(y);
        app.detach();
        open(dir.path(), "a");
        let mut patience = crate::patience::Patience::new("the failed start to end the wait");
        while !asked(&app) && !flash(&app).contains("can't detach") {
            app.apply_pane_starts();
            app.state.mode = Mode::Normal;
            app.drain_pane_output();
            settle(&mut app);
            patience.tick(|| format!("{:?} {:?}", notice(&app), flash(&app)));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(asked(&app), "refused: {:?}", flash(&app));
    });
}

/// A real `:q` answered no leaves the wait, one answered yes ends it.
#[test]
fn a_quit_answered_no_leaves_the_wait_and_esc_still_stops_it() {
    with_a_starting_tab(|app, dir| {
        focus_pane(app, false);
        app.detach();
        let _ = app.dispatch_command("q");
        assert!(matches!(app.state.mode, Mode::Prompting(_)), "premise");
        app.handle_key(super::key('n')).unwrap();
        settle(app);
        assert_ne!(notice(app), "", "the no ended the wait");
        assert!(app.input_held_for_handover(Some(&ESC)));
        open(dir, "a");
        land(app);
        settle(app);
        end(app);
        assert!(!asked(app));
    });
}
