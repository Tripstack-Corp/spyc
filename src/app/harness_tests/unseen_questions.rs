//! A question a background result raises comes up under whatever the user is
//! typing, or with no terminal there: only a key typed after a frame showed it
//! answers it. A question the user's own key raised takes what was typed ahead.

use super::claude_home::tick;
use super::jar_start::short_dir;
use super::*;

/// Where the apps here list. A pass of the loop moves the process there, and
/// every test beside this one with it, so it outlives the run.
fn crate_dir() -> std::path::PathBuf {
    std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap()
}

/// What the question up now says.
fn question(app: &App) -> Option<String> {
    match &app.state.mode {
        Mode::Prompting(p) => Some(p.prefix.clone()),
        Mode::Normal => None,
    }
}

/// `code`, read by the input reader before the last frame drawn, taken by the
/// loop now.
fn taken(app: &mut App, code: KeyCode) -> Vec<Effect> {
    app.runtime.inputs_handled += 1;
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
        .unwrap()
}

/// `code` typed now, and taken.
fn typed(app: &mut App, code: KeyCode) -> Vec<Effect> {
    read(app);
    taken(app, code)
}

fn read(app: &App) {
    (app.runtime.inputs_read).fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// What is up now drawn, as the loop draws a frame.
fn drawn(app: &mut App) {
    let sent = (app.runtime.inputs_read).load(std::sync::atomic::Ordering::SeqCst);
    app.note_frame_drawn(sent);
}

/// The question `raise` leaves for the loop's next pass, which says `says`,
/// isn't answered by `code` typed before a frame shows it, and is after.
fn only_once_drawn(raise: impl Fn(&mut App), says: &str, code: KeyCode) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = crate_dir();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("cat", &dir));
        app.state.mode = Mode::Normal;
        raise(&mut app);
        tick(&mut app, &mut RunCtx::for_test());
        let asked =
            question(&app).unwrap_or_else(|| panic!("nothing asked: {:?}", app.flash_text()));
        assert!(asked.contains(says), "premise: another question: {asked}");

        let effects = typed(&mut app, code);
        assert_eq!(
            question(&app).as_deref(),
            Some(asked.as_str()),
            "a key typed before the question was drawn answered it"
        );
        assert!(effects.is_empty(), "and it did something");
        // Nor does another pass of the loop let one through.
        tick(&mut app, &mut RunCtx::for_test());
        typed(&mut app, code);
        assert!(
            question(&app).is_some(),
            "the next pass let a key answer it"
        );

        read(&app);
        drawn(&mut app);
        taken(&mut app, code);
        assert!(question(&app).is_some(), "typed before the frame was out");
        typed(&mut app, code);
        assert_ne!(
            question(&app).as_deref(),
            Some(asked.as_str()),
            "a key typed once it was drawn answers nothing"
        );
    });
}

#[test]
fn a_running_scripts_question_waits_to_be_drawn() {
    only_once_drawn(
        |app| {
            app.runtime.lua_inflight = Some(crate::app::lua::LuaInflight {
                name: "slow".to_string(),
                started_at: RunCtx::for_test()
                    .last_refresh
                    .checked_sub(std::time::Duration::from_secs(3))
                    .unwrap(),
                prompted: false,
            });
        },
        "keep waiting?",
        KeyCode::Char('j'),
    );
}

#[test]
fn a_large_pipes_question_waits_to_be_drawn() {
    only_once_drawn(
        |app| {
            app.runtime.file_results.land((
                app.state.active,
                crate::app::file_ops::FileOutcome::PipedContent {
                    payload: vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES + 1],
                    count: 1,
                    skipped: 0,
                },
            ));
        },
        "to this tab? [y/N]",
        KeyCode::Char('y'),
    );
}

/// `Enter` means yes here, and it is the key that opened the archive. It comes up only where
/// the list has the keys.
#[test]
fn an_archives_question_waits_to_be_drawn() {
    only_once_drawn(
        |app| {
            app.state.set_focus_pane_or_list(false);
            app.file_archive_outcome(crate::app::archive_ops::ArchiveOutcome::NeedsConfirm {
                path: app.state.cur().listing.dir.join("pkg.zip"),
                question: "pkg.zip unpacks to 9 GB. Read it?".to_string(),
                then: None,
            });
        },
        "Read it? [Y/n]",
        KeyCode::Enter,
    );
}

/// A question the user's own key raised is theirs to answer ahead: a pass of
/// the loop between the two keys changes nothing.
#[test]
fn a_question_the_users_key_raised_takes_a_key_typed_ahead() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = crate_dir();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("cat", &dir));
        app.quit_command();
        assert!(
            question(&app).is_some_and(|q| q.contains("quit anyway?")),
            "premise: `:q` asks"
        );
        tick(&mut app, &mut RunCtx::for_test());
        typed(&mut app, KeyCode::Char('n'));
        assert_eq!(question(&app), None, "the `n` typed ahead was dropped");
    });
}

/// The offer to wire an agent comes up as the user types to that agent (#326).
/// What was typed before it was drawn is the agent's, `y` too, and the
/// question stays to be answered.
#[test]
fn keys_typed_to_an_agent_before_its_question_is_drawn_are_the_agents() {
    use crate::state::sessions::AgentKind;
    let tmp = short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        crate::wiring::with_env(super::shell_agents::wiring_env(&root), || {
            let bin = super::shell_agents::fake_agents(&root);
            let mut app = App::test_app_in_jars(crate_dir(), &tmp);
            app.view.mcp_running = true;
            assert!(app.open_landed_tab_in("sh", &root));
            let line = super::shell_agents::run_fake_agent(&bin.join("claude"));
            (app.runtime.project_mut().pane_tabs.as_mut().unwrap())
                .active_mut()
                .send_bytes(line.as_bytes())
                .unwrap();
            let mut ctx = RunCtx::for_test();
            let mut patience = crate::patience::Patience::new("the offer to wire claude");
            while question(&app).is_none() {
                patience.tick(|| format!("{:?}", app.flash_text()));
                tick(&mut app, &mut ctx);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let asked = question(&app);
            for c in ['h', 'y'] {
                let effects = typed(&mut app, KeyCode::Char(c));
                assert!(
                    matches!(effects.as_slice(), [Effect::SendToPane { .. }]),
                    "`{c}` didn't go to the agent"
                );
                assert_eq!(question(&app), asked, "`{c}` answered the question");
            }
            assert_eq!(
                crate::state::wiring_consent::answer(AgentKind::Claude),
                None,
                "a key typed to the agent was taken for an answer"
            );
            drawn(&mut app);
            typed(&mut app, KeyCode::Char('n'));
            assert_eq!(question(&app), None);
            assert_eq!(
                crate::state::wiring_consent::answer(AgentKind::Claude),
                Some(false)
            );
        });
    });
}

/// The same for an agent in a tab opened with `^a c`: the question comes with the key that
/// opens it, and is no question that key's user could have seen (#2766).
#[test]
fn a_y_typed_right_after_the_key_that_opens_an_agents_tab_is_the_agents() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        crate::wiring::with_env(super::shell_agents::wiring_env(&root), || {
            let claude = root.join("claude");
            crate::fork_lock::write_file(&claude, "#!/bin/sh\nexec cat\n").unwrap();
            std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
            let mut app = App::test_app_in_jars(crate_dir(), &tmp);
            app.view.mcp_running = true;
            let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
            for key in [ctrl('a'), KeyCode::Char('c').into(), ctrl('u')] {
                app.handle_key(key).unwrap();
            }
            for c in claude.to_str().unwrap().chars() {
                typed(&mut app, KeyCode::Char(c));
            }
            typed(&mut app, KeyCode::Enter);
            let asked = question(&app);
            assert!(
                asked.as_ref().is_some_and(|q| q.contains("live status")),
                "premise: it asks: {asked:?}"
            );
            for c in ['y', 'n'] {
                let effects = typed(&mut app, KeyCode::Char(c));
                assert!(
                    matches!(effects.as_slice(), [Effect::SendToPane { .. }]),
                    "`{c}` didn't go to the agent"
                );
                assert_eq!(question(&app), asked, "`{c}` answered the question");
            }
        });
    });
}

/// An agent found in a shell tab while a delete is asked about leaves that
/// question up, for the user's next key to answer. The offer to wire the agent
/// comes once nothing is asked, and waits to be drawn as any does.
#[test]
fn the_offer_to_wire_an_agent_waits_until_no_question_stands() {
    let tmp = short_dir();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&root.join("state"), || {
        crate::wiring::with_env(super::shell_agents::wiring_env(&root), || {
            let mut app = App::test_app_in_jars(crate_dir(), &tmp);
            app.view.mcp_running = true;
            let mut asked = None;
            let found = super::shell_agents::looked_as(&mut app, &root, |app| {
                app.state.refresh_listing();
                app.apply(&Action::RemovePrompt(None)).unwrap();
                asked = question(app);
            });
            assert!(found, "premise: the agent was found");
            assert!(
                asked.as_ref().is_some_and(|q| q.starts_with("remove ")),
                "premise: the delete asks: {asked:?}"
            );
            assert_eq!(question(&app), asked, "the offer took its place");
            let mut ctx = RunCtx::for_test();
            tick(&mut app, &mut ctx);
            assert_eq!(question(&app), asked, "the next pass put it up");
            typed(&mut app, KeyCode::Char('n'));
            assert_eq!(question(&app), None);

            let mut patience = crate::patience::Patience::new("the offer, read on a worker");
            while question(&app).is_none() {
                patience.tick(|| format!("{:?}", app.flash_text()));
                tick(&mut app, &mut ctx);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let offer = question(&app);
            assert!(
                offer.as_ref().is_some_and(|q| q.contains("live status")),
                "another question came: {offer:?}"
            );
            typed(&mut app, KeyCode::Char('n'));
            assert_eq!(question(&app), offer, "answered before it was drawn");
        });
    });
}

/// What `effects` typed to the task in front.
fn typed_to_the_task(effects: &[Effect]) -> Option<&[u8]> {
    match effects {
        [Effect::SendToCapture { bytes }] => Some(bytes),
        _ => None,
    }
}

/// A `!` command in front, as `:fg` brings a task back, and the question of a large pipe begun
/// before come up over it.
fn asked_over_a_task(test: impl FnOnce(&mut App, &str)) {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = crate_dir();
        let mut app = App::test_app_in_jars(dir.clone(), &tmp);
        assert!(app.open_landed_tab_in("cat", &dir));
        app.state.mode = Mode::Normal;
        app.start_landed_capture("cat", "cat", "cat");
        app.runtime.file_results.land((
            app.state.active,
            crate::app::file_ops::FileOutcome::PipedContent {
                payload: vec![b'x'; crate::pane::pty_host::MAX_INPUT_BYTES + 1],
                count: 1,
                skipped: 0,
            },
        ));
        tick(&mut app, &mut RunCtx::for_test());
        assert!(app.runtime.pending_capture.is_some(), "premise: it runs");
        let asked = question(&app).expect("premise: asked");
        assert!(asked.contains("to this tab? [y/N]"), "premise: {asked}");
        test(&mut app, &asked);
    });
}

/// Whether `effects` are the pipe's, which its question's `y` sends.
fn piped(effects: &[Effect]) -> bool {
    matches!(
        effects,
        [Effect::SendToPane {
            input: crate::app::effect::PaneInput::ConfirmedPipe { .. },
            ..
        }]
    )
}

/// #2780: what is typed before the question is drawn is the task's, `y` too. The next key
/// answers, and the task has the keys again.
#[test]
fn a_question_over_a_task_takes_the_key_typed_once_it_is_drawn() {
    asked_over_a_task(|app, asked| {
        let before = typed(app, KeyCode::Char('y'));
        assert_eq!(typed_to_the_task(&before), Some(&b"y"[..]), "{before:?}");
        assert_eq!(question(app).as_deref(), Some(asked), "it was answered");
        read(app);
        drawn(app);
        let ahead = taken(app, KeyCode::Char('y'));
        assert_eq!(typed_to_the_task(&ahead), Some(&b"y"[..]), "{ahead:?}");
        assert_eq!(question(app).as_deref(), Some(asked), "it was answered");

        let answer = typed(app, KeyCode::Char('y'));
        assert!(piped(&answer), "the task got the answer: {answer:?}");
        assert_eq!(question(app), None, "the question got no key");
        let after = typed(app, KeyCode::Char('y'));
        assert_eq!(typed_to_the_task(&after), Some(&b"y"[..]), "{after:?}");
    });
}

/// The same of a paste, which answers nothing.
#[test]
fn a_paste_at_a_question_over_a_task_is_not_the_tasks() {
    asked_over_a_task(|app, asked| {
        let paste = |app: &mut App| {
            read(app);
            app.runtime.inputs_handled += 1;
            app.handle_paste("secret".to_string())
        };
        let before = paste(app);
        assert_eq!(typed_to_the_task(&before), Some(&b"secret"[..]));
        drawn(app);
        let after = paste(app);
        assert!(after.is_empty(), "the task got it: {after:?}");
        assert_eq!(question(app).as_deref(), Some(asked));
    });
}

/// A task that ends leaves its output in front, and the question up over it still has the keys.
#[test]
fn a_question_over_a_task_keeps_the_keys_when_the_task_ends() {
    asked_over_a_task(|app, _| {
        drawn(app);
        app.runtime.pending_capture = None;
        assert!(app.view.project().pager.is_some(), "premise: its output");
        typed(app, KeyCode::Char('y'));
        assert_eq!(question(app), None, "the question got no key");
    });
}

/// The task's screen can cover the prompt row, so the question is drawn over it.
#[test]
fn a_question_over_a_task_is_drawn_over_its_screen() {
    asked_over_a_task(|app, _| {
        app.view.project_mut().pager.as_mut().unwrap().full_width = true;
        let buf = super::clicks::drawn(app);
        let shown = buf.content().iter().map(ratatui::buffer::Cell::symbol);
        let shown: String = shown.collect();
        assert!(shown.contains("to this tab? [y/N]"), "it isn't drawn");
    });
}

/// A click on the question's `y` answers it, once it was seen, and types nothing to the task.
#[test]
fn a_click_answers_a_question_over_a_task() {
    let _lock = crate::mouse_test_lock();
    asked_over_a_task(|app, asked| {
        crate::set_mouse_capture_for_test(true);
        let click = |app: &mut App| {
            let (x, y) = super::clicks::drawn_at(app, "[y/N]");
            read(app);
            app.runtime.inputs_handled += 1;
            app.handle_mouse(crossterm::event::MouseEvent {
                kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: x + 1,
                row: y,
                modifiers: KeyModifiers::NONE,
            })
        };
        let before = click(app);
        assert!(before.is_empty(), "the task got it: {before:?}");
        assert_eq!(question(app).as_deref(), Some(asked), "it was answered");
        drawn(app);
        let after = click(app);
        crate::set_mouse_capture_for_test(false);
        assert!(piped(&after), "the task got it: {after:?}");
        assert_eq!(question(app), None, "the click answered nothing");
    });
}

/// A help page over a command's output hides the prompt row, so a frame of it shows no question.
/// A key typed as the output is back, before the next frame, answers nothing.
#[test]
fn a_question_hidden_by_a_help_page_is_not_seen_until_the_output_is_back() {
    asked_over_a_task(|app, asked| {
        app.runtime.pending_capture = None;
        typed(app, KeyCode::Char('H'));
        let help = app.view.project().pager.as_ref();
        assert!(
            help.is_some_and(crate::ui::pager::PagerView::is_help),
            "premise: the help"
        );
        drawn(app);
        typed(app, KeyCode::Char('q'));
        assert!(app.capture_is_in_front(), "premise: the output is back");
        typed(app, KeyCode::Char('y'));
        assert_eq!(question(app).as_deref(), Some(asked), "it was answered");
    });
}

/// #2780: the question of a script that runs on waits while a `!` command runs in front, as it
/// does over the editor. Any key but `y` stops the script, and a key meant for the command, a
/// password's too, would be that. It comes up once the command has ended.
#[test]
fn a_running_scripts_question_waits_while_a_task_runs() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(crate_dir(), &tmp);
        app.start_landed_capture("cat", "cat", "cat");
        app.runtime.lua_inflight = Some(crate::app::lua::LuaInflight {
            name: "slow".to_string(),
            started_at: RunCtx::for_test()
                .last_refresh
                .checked_sub(std::time::Duration::from_secs(3))
                .unwrap(),
            prompted: false,
        });
        tick(&mut app, &mut RunCtx::for_test());
        assert!(app.runtime.pending_capture.is_some(), "premise: it runs");
        assert_eq!(question(&app), None, "asked over the task");
        drawn(&mut app);
        let key = typed(&mut app, KeyCode::Char('n'));
        assert_eq!(typed_to_the_task(&key), Some(&b"n"[..]), "{key:?}");
        assert!(
            app.runtime.lua_inflight.is_some(),
            "the task's key stopped the script"
        );

        app.runtime.pending_capture = None;
        tick(&mut app, &mut RunCtx::for_test());
        let asked = question(&app).unwrap_or_else(|| panic!("never asked: {:?}", app.flash_text()));
        assert!(asked.contains("keep waiting?"), "another question: {asked}");
    });
}

/// A full-screen image hides the prompt row, so a frame of it shows no question. A key typed as
/// the image goes, before the next frame, answers nothing (#2780).
#[test]
fn a_question_hidden_by_a_full_screen_image_is_not_seen_until_it_goes() {
    let tmp = short_dir();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app_in_jars(crate_dir(), &tmp);
        let picture = image::DynamicImage::new_rgb8(4, 1);
        let picker = ratatui_image::picker::Picker::halfblocks();
        let protocol = crate::app::image_ops::raster_to_protocol(picture, &picker, 1, 1).unwrap();
        app.view.image_view = Some(crate::app::ImageView {
            protocol,
            encoded: Vec::<u8>::new().into(),
            ext: "png",
            dims: (4, 1),
            origin: crate::app::image_ops::ImageOrigin::Pending { seq: 0 },
            dark: false,
            flash: None,
        });
        app.runtime.lua_inflight = Some(crate::app::lua::LuaInflight {
            name: "slow".to_string(),
            started_at: RunCtx::for_test()
                .last_refresh
                .checked_sub(std::time::Duration::from_secs(3))
                .unwrap(),
            prompted: false,
        });
        tick(&mut app, &mut RunCtx::for_test());
        let asked = question(&app).expect("premise: asked");
        assert!(asked.contains("keep waiting?"), "premise: {asked}");
        drawn(&mut app);
        typed(&mut app, KeyCode::Esc);
        assert!(app.view.image_view.is_none(), "premise: the image went");
        typed(&mut app, KeyCode::Char('n'));
        assert_eq!(
            question(&app).as_deref(),
            Some(asked.as_str()),
            "it was answered"
        );
        assert!(app.runtime.lua_inflight.is_some(), "the script was stopped");
    });
}
