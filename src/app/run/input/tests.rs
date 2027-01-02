use std::path::Path;
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::app::{App, Effect, RunCtx};
use crate::mcp_cmd::{McpCommand, McpRequest};
use crate::pane::{AgentActivity, ReportedStatus};

/// An app on a folder of its own, with `cmd` in a focused pane.
fn with_pane(cmd: &str, test: impl FnOnce(&mut App)) {
    let _lock = crate::mouse_test_lock();
    let tmp = crate::pane::jar::test_dir::TestDir::new("ji");
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app_in_jars(tmp.path().to_path_buf(), &tmp);
        app.view.term_size = (100, 40);
        open(&mut app, cmd, tmp.path());
        app.set_pane_focus(true);
        app.snapshot_pane_routing();
        app.state.flash = None;
        test(&mut app);
        crate::set_mouse_capture_for_test(false);
    });
}

/// A tab running `cmd`, landed, what its jar had to replay read and the full
/// repaint a landing asks for taken, as the loop's next pass does.
fn open(app: &mut App, cmd: &str, dir: &Path) {
    assert!(app.open_landed_tab_in(cmd, dir));
    crate::patience::until("the replay to be read", Duration::from_millis(1), || {
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        tabs.active().host.replay_ended()
    });
    app.step_pager_repaint();
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// Take `ev` in at `now` as the loop does. Whether a frame is due, and how many
/// inputs were sent to a program.
fn take(app: &mut App, ev: Event, now: Instant) -> (bool, usize) {
    let mut ctx = RunCtx::for_test();
    let mut sent = 0;
    app.take_input(ev, now, &mut ctx, &mut |app, effects| {
        for effect in effects {
            if let Effect::SendToPane {
                target,
                input,
                on_ok,
                err_prefix,
            } = effect
            {
                sent += 1;
                app.execute_pane_input(target, input, on_ok, err_prefix);
            }
        }
    })
    .unwrap();
    (ctx.draw.is_dirty(), sent)
}

/// [`take`], at the app's start: only an arrow's time matters.
fn take_now(app: &mut App, ev: Event) -> (bool, usize) {
    let now = app.view.started_at;
    take(app, ev, now)
}

fn type_key(app: &mut App, code: KeyCode) -> (bool, usize) {
    take_now(app, key(code))
}

/// A key held behind lines that wait for the shell is counted beside its tab,
/// and the shell echoes nothing of it: spyc draws it itself.
#[test]
fn a_key_held_behind_waiting_lines_is_drawn() {
    // With no such terminal, no bash asks for pastes to be marked.
    with_pane("env TERM=dumb sh", |app| {
        take_now(app, Event::Paste("one\ntwo\n".into()));
        assert!(app.active_lines_held().is_some(), "premise: held");
        app.state.flash = None;
        assert_eq!(type_key(app, KeyCode::Char('x')), (true, 1));
        let held = app.active_lines_held().unwrap().to_string();
        assert_eq!(held, "2 lines and 1 key");
    });
}

/// A typed key changes nothing spyc draws until the program echoes it.
#[test]
fn a_key_sent_to_a_program_draws_no_frame_of_its_own() {
    with_pane("cat", |app| {
        for c in "git log".chars() {
            assert_eq!(type_key(app, KeyCode::Char(c)), (false, 1), "{c:?}");
        }
        assert_eq!(type_key(app, KeyCode::Backspace), (false, 1));
    });
}

/// Its echo is output, and output is drawn at a pace: not this one.
#[test]
fn the_output_after_a_key_a_program_took_is_drawn_at_once() {
    with_pane("cat", |app| {
        let mut ctx = RunCtx::for_test();
        let start = app.view.started_at;
        let at = |ms| start + Duration::from_millis(ms);
        let draws = |ctx: &mut RunCtx, ms| {
            ctx.draw.mark(1);
            ctx.wait(at(ms));
            ctx.draw.take(at(ms))
        };
        assert!(draws(&mut ctx, 0) && !draws(&mut ctx, 1), "output is paced");
        for ev in [key(KeyCode::Char('a')), Event::Paste("text".into())] {
            let mut ctx = RunCtx::for_test();
            assert!(draws(&mut ctx, 0));
            app.take_input(ev.clone(), at(1), &mut ctx, &mut |_, _| {})
                .unwrap();
            assert!(draws(&mut ctx, 2) && draws(&mut ctx, 3), "{ev:?}");
        }
    });
}

/// The wheel over a program that takes the mouse is the program's.
#[test]
fn a_wheel_tick_sent_to_a_program_draws_no_frame_of_its_own() {
    with_pane(
        "/bin/sh -c 'printf \"\\033[?1000h\\033[?1006hREADY\"; cat'",
        |app| {
            let mut patience = crate::patience::Patience::new("the program to start");
            loop {
                app.drain_pane_output();
                let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
                let lines = tabs.active().visible_lines();
                if lines.iter().any(|line| line.contains("READY")) {
                    break;
                }
                patience.tick(|| lines.concat());
                std::thread::sleep(Duration::from_millis(10));
            }
            crate::set_mouse_capture_for_test(true);
            let layout = app.frame_layout(ratatui::layout::Rect::new(0, 0, 100, 40));
            let pane = layout.pane.expect("a pane is open");
            let at = |kind| {
                Event::Mouse(MouseEvent {
                    kind,
                    column: pane.x + 3,
                    row: pane.y + 3,
                    modifiers: KeyModifiers::NONE,
                })
            };
            let tick = at(MouseEventKind::ScrollUp);
            assert_eq!(take_now(app, tick.clone()), (false, 1));
            // A press may move the focus, and a flash up is spyc's own.
            let press = at(MouseEventKind::Down(MouseButton::Left));
            assert!(take_now(app, press).0, "a press");
            app.state.flash_info("up");
            assert!(take_now(app, tick).0, "a tick under a flash");
        },
    );
}

/// An arrow the wheel throttle drops moves nothing.
#[test]
fn a_dropped_arrow_draws_nothing() {
    with_pane("cat", |app| {
        app.set_pane_focus(false);
        app.snapshot_pane_routing();
        app.seed_rows(&["a", "b", "c"]);
        crate::set_mouse_capture_for_test(false);
        let now = app.view.started_at;
        assert_eq!(take(app, key(KeyCode::Down), now), (true, 0));
        assert_eq!(app.state.cur().cursor.index, 1);
        let soon = now + Duration::from_millis(5);
        assert_eq!(take(app, key(KeyCode::Down), soon), (false, 0));
        assert_eq!(app.state.cur().cursor.index, 1);
    });
}

#[test]
fn the_window_s_focus_draws_nothing() {
    with_pane("cat", |app| {
        for ev in [Event::FocusGained, Event::FocusLost] {
            assert_eq!(take_now(app, ev), (false, 0));
        }
    });
}

/// A key sent on also takes away what was up until the next key.
#[test]
fn a_key_sent_to_a_program_redraws_what_it_takes_down() {
    with_pane("cat", |app| {
        app.state.flash_info("until the next key");
        assert_eq!(type_key(app, KeyCode::Char('x')), (true, 1), "a flash");
        assert!(app.state.flash.is_none(), "premise: the key ends it");
        assert_eq!(type_key(app, KeyCode::Char('x')), (false, 1), "once");

        app.view.pane_selection = Some(((0, 0), (0, 4)));
        assert_eq!(type_key(app, KeyCode::Char('x')), (true, 1), "a selection");
        assert!(app.view.pane_selection.is_none(), "premise: and this");
    });
}

/// Each thing spyc shows that the next input may take down or change counts
/// as shown, one at a time: else a key sent on quietly leaves it standing.
#[test]
fn each_thing_shown_over_a_program_may_redraw() {
    use crate::app::mouse::{ChromeSelection, ListSelection};
    use crate::app::{ChordHint, Mode, Prompt, PromptKind};
    /// What is shown, and how it is put up or taken down.
    type Show = (&'static str, fn(&mut App, bool));
    let shows: [Show; 6] = [
        ("a list selection", |app, on| {
            app.view.list_selection = on.then_some(ListSelection {
                side: crate::app::state::Side::Left,
                anchor: 0,
                focus: 1,
                full_path: false,
                on_mark: false,
                pressed: (0, 0),
            });
        }),
        ("a chrome selection", |app, on| {
            app.view.chrome_selection = on.then_some(ChromeSelection {
                y: 0,
                anchor_col: 0,
                focus_col: 3,
                whole_row: false,
            });
        }),
        ("the which-key popup", |app, on| {
            app.view.chord_hint = on.then(|| ChordHint {
                title: "g".into(),
                entries: Vec::new(),
                rows: Vec::new(),
                headings: Vec::new(),
                head: Vec::new(),
                prefix: "g",
                menu: None,
            });
        }),
        ("the activity overlay", |app, on| {
            app.view.show_activity = on;
        }),
        ("a pending chord", |app, on| {
            if on {
                app.state.resolver.enter_leader();
            } else {
                app.state.resolver.cancel();
            }
        }),
        ("an open prompt", |app, on| {
            app.state.mode = if on {
                Mode::Prompting(Prompt::simple(PromptKind::RemoveConfirm, "asked"))
            } else {
                Mode::Normal
            };
        }),
    ];
    with_pane("cat", |app| {
        let mut missed = Vec::new();
        for (what, show) in shows {
            assert!(!app.input_may_redraw(), "premise, before {what}");
            show(app, true);
            if !app.input_may_redraw() {
                missed.push(what);
            }
            show(app, false);
        }
        assert!(missed.is_empty(), "not counted as shown: {missed:?}");
    });
}

/// The keys that answer an agent also change its dot.
#[test]
fn a_key_that_settles_a_tab_s_dot_redraws_it() {
    with_pane("cat", |app| {
        for code in [KeyCode::Enter, KeyCode::Esc] {
            let now = app.view.started_at;
            let blocked = AgentActivity::Blocked;
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            let info = tabs.active_info_mut();
            info.reported = Some(ReportedStatus::new(
                blocked,
                now,
                now + Duration::from_secs(60),
            ));
            info.activity = blocked;
            assert_eq!(type_key(app, code), (true, 1), "{code:?}");
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            assert!(tabs.active_info().reported.is_none(), "premise: {code:?}");
        }
    });
}

/// A failed send is said at once: no echo comes to redraw for it.
#[test]
fn a_key_a_program_can_t_take_redraws_the_error() {
    with_pane("cat", |app| {
        let mut ctx = RunCtx::for_test();
        app.take_input(
            key(KeyCode::Char('x')),
            app.view.started_at,
            &mut ctx,
            &mut |app, _| app.state.flash_error("pane input: full"),
        )
        .unwrap();
        assert!(ctx.draw.is_dirty());
    });
}

/// A key spyc takes itself, a paste and a resize redraw, and a resize also
/// repaints in full, as a return from `$` does.
#[test]
fn what_spyc_takes_itself_redraws() {
    with_pane("cat", |app| {
        assert!(take_now(app, Event::Paste("text".into())).0);
        let leader = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(take_now(app, Event::Key(leader)), (true, 0));
        assert!(type_key(app, KeyCode::Char('k')).0, "the chord's key");
        app.view.needs_full_repaint = false;
        assert!(take_now(app, Event::Resize(90, 30)).0);
        assert_eq!(app.step_pager_repaint(), (true, true), "a full repaint");
        assert_eq!(app.step_pager_repaint(), (false, false), "and only one");
    });
}

fn mcp_draws(app: &mut App, command: McpCommand) -> bool {
    let (reply, _answer) = std::sync::mpsc::channel();
    let mut ctx = RunCtx::for_test();
    ctx.mcp_pending.push(McpRequest {
        command,
        reply,
        project: Some(app.state.active),
        pane_id: None,
        conn: None,
    });
    app.drain_mcp_pending(&mut ctx)
}

/// An agent's reads change nothing on the screen; its tally does while the
/// activity overlay shows it, and so does what it asks spyc to do.
#[test]
fn an_agent_s_reads_draw_nothing() {
    with_pane("cat", |app| {
        let called = || McpCommand::ToolCalled {
            name: "get_spyc_context".into(),
            conn: None,
        };
        let project = app.state.active;
        let context = McpCommand::CallerContext {
            pane_id: None,
            project,
        };
        assert!(!mcp_draws(app, called()), "a tool's tally");
        assert!(!mcp_draws(app, context), "get_spyc_context");
        assert!(!mcp_draws(app, McpCommand::ListScopes), "list_scopes");
        assert!(mcp_draws(app, McpCommand::ClearPicks), "clear_picks");
        // Its read of the jars can last long enough to show spyc cooking.
        let pane_info = McpCommand::GetPaneInfo {
            pane_id: None,
            all: true,
        };
        assert!(mcp_draws(app, pane_info), "get_pane_info");
        app.view.show_activity = true;
        assert!(mcp_draws(app, called()), "a tally on the screen");
    });
}

/// A settled app has no frame to draw, however often its loop goes round.
#[test]
fn an_idle_app_marks_no_frame() {
    with_pane("cat", |app| {
        while app.drain_pane_output().0 {}
        let mut ctx = RunCtx::for_test();
        for _ in 0..100 {
            assert!(!app.drain_pane_output().0);
            assert_eq!(app.step_pager_repaint(), (false, false));
            assert!(!app.drain_mcp_pending(&mut ctx));
            app.settle_chord_hint(app.view.started_at, &mut ctx);
        }
        assert!(!ctx.draw.is_dirty());
    });
}

/// What a frame shows now.
fn shown(app: &mut App) -> ratatui::buffer::Buffer {
    let backend = ratatui::backend::TestBackend::new(100, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().buffer().clone()
}

/// A program that takes all it is sent and prints nothing back.
const SILENT: &str =
    "/bin/sh -c 'stty raw -echo; printf \"\\033[?1002h\\033[?1006hREADY\"; exec cat >/dev/null'";

fn wait_for_ready(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the program to start");
    loop {
        app.drain_pane_output();
        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
        let lines = tabs.active().visible_lines();
        if lines.iter().any(|line| line.contains("READY")) {
            break;
        }
        patience.tick(|| lines.concat());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The rule itself, over whatever a user may type and click in whatever state
/// that leaves: an input that marks no frame leaves the screen as it was.
#[test]
fn an_input_that_marks_no_frame_changes_nothing_shown() {
    use KeyCode::{Backspace, Char, Down, End, Enter, Esc, F, Left, PageUp, Right, Tab, Up};
    let mut n = 0x2545_f491_u32;
    let mut next = move |below: usize| {
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        n as usize % below
    };
    let (mut quiet, mut marked, mut over_keys) = (0, 0, 0);
    for round in 0..40 {
        with_pane(SILENT, |app| {
            wait_for_ready(app);
            crate::set_mouse_capture_for_test(true);
            app.seed_rows(&["a", "b", "c", "d"]);
            // Every third round types at an editor over the list instead.
            let over = round % 3 == 0;
            if over {
                let dir = app.state.cur().listing.dir.clone();
                let context = app.view.project().context_path.clone();
                let wake = app.make_pane_wake();
                let editor = crate::pane::Pane::spawn(SILENT, 24, 80, &dir, &context, wake);
                app.runtime.project_mut().top_overlay = Some(editor.unwrap());
                let mut patience = crate::patience::Patience::new("the editor to start");
                loop {
                    app.drain_pane_output();
                    let lines = app.runtime.project().top_overlay.as_ref().unwrap();
                    let lines = lines.visible_lines().concat();
                    if lines.contains("READY") {
                        break;
                    }
                    patience.tick(|| lines);
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let mut now = app.view.started_at;
            let mut log: Vec<String> = Vec::new();
            for step in 0..60 {
                if step % 12 == 0 {
                    app.set_pane_focus(!over);
                    app.snapshot_pane_routing();
                    let focus = app.state.active_project().focus;
                    over_keys += usize::from(focus == crate::app::state::Focus::Overlay);
                }
                match next(40) {
                    0 => app.state.flash_info("a flash"),
                    1 => app.view.show_activity = !app.view.show_activity,
                    2 => {
                        let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                        tabs.active_info_mut().activity = AgentActivity::Blocked;
                    }
                    _ => {}
                }
                shown(app);
                let before = shown(app);
                now += Duration::from_millis([1, 5, 40, 90][next(4)]);
                let ev = if next(3) == 0 {
                    let button =
                        [MouseButton::Left, MouseButton::Right, MouseButton::Middle][next(3)];
                    let kind = [
                        MouseEventKind::Down(button),
                        MouseEventKind::Up(button),
                        MouseEventKind::Drag(button),
                        MouseEventKind::ScrollUp,
                        MouseEventKind::ScrollDown,
                        MouseEventKind::ScrollLeft,
                        MouseEventKind::Moved,
                    ][next(7)];
                    Event::Mouse(MouseEvent {
                        kind,
                        column: next(100) as u16,
                        row: next(40) as u16,
                        modifiers: KeyModifiers::NONE,
                    })
                } else {
                    let code = [
                        Char('a'),
                        Char('j'),
                        Char('k'),
                        Char('c'),
                        Char('v'),
                        Char('z'),
                        Char('u'),
                        Char('g'),
                        Char(' '),
                        Char('.'),
                        Char('1'),
                        Char(':'),
                        Char('/'),
                        Char('?'),
                        Enter,
                        Esc,
                        Up,
                        Down,
                        Left,
                        Right,
                        Tab,
                        Backspace,
                        PageUp,
                        End,
                        F(10),
                    ][next(25)];
                    let mods = [
                        KeyModifiers::NONE,
                        KeyModifiers::NONE,
                        KeyModifiers::CONTROL,
                        KeyModifiers::SHIFT,
                    ][next(4)];
                    Event::Key(KeyEvent::new(code, mods))
                };
                log.push(format!("{ev:?}"));
                let (dirty, _) = take(app, ev, now);
                if dirty {
                    marked += 1;
                } else {
                    quiet += 1;
                    assert_eq!(shown(app), before, "round {round}: {}", log.join("\n"));
                }
                app.state.should_quit = false;
            }
        });
    }
    assert!(
        quiet > 200 && marked > 200,
        "{quiet} quiet, {marked} marked"
    );
}

/// The same rule for a tab behind the one in view: whatever its program
/// prints, output that marks no frame changes nothing shown.
#[test]
fn background_output_that_marks_no_frame_changes_nothing_shown() {
    let echo = "/bin/sh -c 'stty raw -echo; printf READY; exec cat'";
    with_pane(echo, |app| {
        wait_for_ready(app);
        let dir = app.state.cur().listing.dir.clone();
        open(app, "cat", &dir);
        let said: [&[u8]; 16] = [
            b"text",
            b"\x07",
            b"\x1b]0;a title\x07",
            b"\x1b]2;another\x1b\\",
            b"\x1b]7;file:///tmp\x07",
            b"\x1b]9;a note\x07",
            b"\x1b]9;4;1;50\x07",
            b"\x1b]777;notify;a;b\x07",
            b"\x1b]133;A\x07$ ",
            b"\x1b]133;C\x07",
            b"\x1b]133;D;1\x07",
            b"\x1b]7501;state=working:id=x\x1b\\",
            b"\x1b]7501;state=blocked:id=x\x1b\\",
            b"\x1b]7501;state=clear:id=x\x1b\\",
            b"\x1b[?1049h",
            b"\x1bc",
        ];
        for activity in [
            AgentActivity::Unknown,
            AgentActivity::Idle,
            AgentActivity::Working,
        ] {
            for bytes in said.iter().chain(&said) {
                let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
                assert_eq!(tabs.active_index(), 1, "premise: the first is behind");
                tabs.tabs_mut()[0].info.activity = activity;
                tabs.tabs_mut()[0].pane.send_bytes(bytes).unwrap();
                for _ in 0..12 {
                    shown(app);
                    let before = shown(app);
                    if !app.drain_pane_output().0 {
                        assert_eq!(shown(app), before, "{activity:?} {bytes:?}");
                    }
                    std::thread::sleep(Duration::from_millis(4));
                }
            }
        }
    });
}

/// A flick up over a pane opens its history, and the ticks still coming scroll
/// it. They queue while it mounts, before the frame that parks it at its end.
#[test]
fn ticks_queued_behind_a_history_just_opened_scroll_it() {
    with_pane("cat", |app| {
        crate::set_mouse_capture_for_test(true);
        let lines = (0..500).map(|n| ratatui::text::Line::from(format!("line {n}")));
        app.install_lower_pane_scroll_view("history".into(), lines.collect(), None);
        let area = ratatui::layout::Rect::new(0, 0, 100, 40);
        let pane = app.frame_layout(area).pane.unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..20 {
            let tick = MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: pane.x + 2,
                row: pane.y + 2,
                modifiers: KeyModifiers::NONE,
            };
            tx.send(crate::app::Message::Input(Event::Mouse(tick)))
                .unwrap();
        }
        let mut screen =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 40)).unwrap();
        let mut ctx = RunCtx::for_test();
        let now = ctx.last_refresh;
        // The mount's own frame, owed as the first tick is taken.
        ctx.draw.mark(3);
        loop {
            let wait = ctx.wait(now);
            let first = ctx.receive(&rx, wait.or(Some(Duration::ZERO)));
            if first.is_err() {
                break;
            }
            ctx.take_burst(first, &rx, |ctx, message, _| {
                let Ok(crate::app::Message::Input(ev)) = message else {
                    unreachable!("only inputs were sent");
                };
                app.take_input(ev, now, ctx, &mut |_, _| {})
            })
            .unwrap();
            if ctx.draw.take(now) {
                screen.draw(|frame| app.render(frame)).unwrap();
            }
        }
        let view = app.view.project().scroll_pager.as_ref().unwrap();
        let shown = view.scroll;
        let end = view.lines.len() - usize::from(view.last_viewport_h.get());
        // The first is taken before anything of the history was on the screen.
        assert!(
            shown + 19 <= end + 1,
            "20 ticks up left it at line {shown}, its end is at {end}"
        );
    });
}

/// The wheel sends many events a second: the context is written once they rest, as it
/// is for keys, not over and over meanwhile.
#[test]
fn the_context_is_written_once_the_wheel_rests() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        let mut ctx = RunCtx::for_test();
        let start = ctx.last_context_write;
        let at = |ms| start + Duration::from_millis(ms);
        let wheel = Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 1,
            row: 3,
            modifiers: KeyModifiers::NONE,
        });
        for ms in (200..1200).step_by(50) {
            app.take_input(wheel.clone(), at(ms), &mut ctx, &mut |_, _| {})
                .unwrap();
            app.maybe_write_context(at(ms), &mut ctx);
            assert!(app.view.project().context_dirty, "written at {ms} ms");
        }
        app.maybe_write_context(at(1500), &mut ctx);
        assert!(!app.view.project().context_dirty, "never written");
    });
}
