//! Keys that queued up before the loop came to them (#2652): a paste that no
//! terminal marked is one for each letter. Those a program takes go in one
//! pass and one frame, and each is still handled as it would be alone. What
//! goes through here is what the loop does: a pass, its gates and its frame.

mod at_random;

use std::path::Path;
use std::time::Duration;

use crossterm::event::Event;
use ratatui::{Terminal, TerminalOptions, Viewport, backend::CrosstermBackend, layout::Rect};

use super::esc_guard::{active, claude, statusline, vim};
use super::jar_start::{end, eventually, gated_jar, jar_app, script, short_dir, tabs};
use super::*;
use crate::app::ForegroundExec;
use crate::app::run::Draw;
use crate::pane::AgentActivity;
use crate::pane::jar::place::HOLD;
use crate::test_programs::asks_once_let_and_copies_to;

struct Loop {
    app: App,
    ctx: RunCtx,
    terminal: crate::Tui,
    fg: ForegroundExec,
}

impl Loop {
    fn new(app: App) -> Self {
        let viewport = Viewport::Fixed(Rect::new(0, 0, 100, 32));
        let screen = CrosstermBackend::new(crate::term_out::TermOut::default());
        Self {
            app,
            ctx: RunCtx::for_test(),
            terminal: Terminal::with_options(screen, TerminalOptions { viewport }).unwrap(),
            fg: ForegroundExec {
                park: std::sync::Arc::default(),
                acked: std::sync::Arc::default(),
                reader_done: std::sync::Arc::default(),
                reader: std::thread::current(),
            },
        }
    }

    /// Queue `inputs`, then go round until all are taken: how many each pass
    /// took, `after` seeing the app at each pass's frame.
    fn passes(&mut self, inputs: &[Event], mut after: impl FnMut(&App)) -> Vec<usize> {
        let (tx, rx) = std::sync::mpsc::channel();
        for ev in inputs {
            tx.send(Message::Input(ev.clone())).unwrap();
        }
        let read = &self.app.runtime.inputs_read;
        read.fetch_add(inputs.len() as u64, std::sync::atomic::Ordering::SeqCst);
        let (_unused, read_err) = std::sync::mpsc::channel();
        let done = std::sync::atomic::AtomicBool::new(false);
        let mut passes = Vec::new();
        loop {
            self.app.apply_pane_starts();
            self.app.drain_pane_output();
            self.app.snapshot_pane_routing();
            // Its frame was drawn.
            self.ctx.draw = Draw::default();
            let first = self.ctx.receive(&rx, Some(Duration::ZERO));
            if first.is_err() {
                return passes;
            }
            let mut taken = 0;
            let (terminal, fg) = (&mut self.terminal, &self.fg);
            self.app
                .take_pass(&mut self.ctx, first, &rx, &mut |app, ctx, message| {
                    taken += 1;
                    app.dispatch_effective(message, terminal, fg, &done, &read_err, ctx)
                })
                .unwrap();
            passes.push(taken);
            after(&self.app);
        }
    }

    fn queue(&mut self, keys: &str) -> Vec<usize> {
        self.passes(&typed(keys), |_| {})
    }
}

/// `keys` as a terminal types them: `^x` a control key, `\x1b` `Esc`.
fn typed(keys: &str) -> Vec<Event> {
    let mut chars = keys.chars();
    let mut events = Vec::new();
    while let Some(c) = chars.next() {
        let (code, mods) = match c {
            '^' => (KeyCode::Char(chars.next().unwrap()), KeyModifiers::CONTROL),
            '\n' => (KeyCode::Enter, KeyModifiers::NONE),
            '\x1b' => (KeyCode::Esc, KeyModifiers::NONE),
            c => (KeyCode::Char(c), KeyModifiers::NONE),
        };
        events.push(Event::Key(KeyEvent::new(code, mods)));
    }
    events
}

/// A program that copies what it reads to `dir/read`, once `dir/let` is there.
fn reader(dir: &Path) -> String {
    let body = asks_once_let_and_copies_to(&dir.join("let"), "", &dir.join("read"));
    script(dir, "reader.sh", &body).display().to_string()
}

/// Wait until the reader has read as much as `wanted`; what it read.
fn read(on: &mut Loop, dir: &Path, wanted: &str) -> String {
    let mut got = Vec::new();
    eventually("the program to read all it was typed", || {
        on.app.apply_pane_starts();
        on.app.drain_pane_output();
        got = std::fs::read(dir.join("read")).unwrap_or_default();
        got.len() >= wanted.len()
    });
    String::from_utf8_lossy(&got).into_owned()
}

/// A tab in front, its reader reading.
fn with_reader(test: impl FnOnce(&mut Loop, &Path)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        std::fs::write(dir.path().join("let"), "").unwrap();
        let mut app = App::test_app_in_jars(dir.path().to_path_buf(), &dir);
        assert!(app.open_landed_tab_in(&reader(dir.path()), dir.path()));
        app.set_pane_focus(true);
        eventually("the program to set its terminal", || {
            app.drain_pane_output();
            dir.path().join("read.raw").exists()
        });
        app.state.flash = None;
        let mut on = Loop::new(app);
        test(&mut on, dir.path());
        end(&mut on.app);
    });
}

/// 6,000 letters and line ends that wait take 24 passes, not 6,000, and the
/// program reads each once and in order.
#[test]
fn a_paste_nothing_marked_takes_a_pass_for_many_keys() {
    with_reader(|on, dir| {
        let text: String = (0..6000)
            .map(|n| match n % 80 {
                79 => '\n',
                n => char::from(b'a' + (n % 26) as u8),
            })
            .collect();
        let passes = on.queue(&text);
        assert_eq!(passes.iter().sum::<usize>(), text.len());
        assert!(passes.len() <= 24, "{} passes", passes.len());
        assert_eq!(read(on, dir, &text), text.replace('\n', "\r"));
    });
}

/// The keys of a chord, `Esc` and `^c` each have a pass and a frame of their
/// own among keys for the program, and those spyc takes are never sent.
#[test]
fn a_chord_an_esc_and_an_interrupt_keep_a_pass_of_their_own() {
    with_reader(|on, dir| {
        // `^a c` asks for a command, `^c` gives it up.
        assert_eq!(on.queue("abc^ac^cde"), [3, 1, 1, 1, 2]);
        assert_eq!(on.queue("fg\x1bhi^cjk"), [2, 1, 2, 1, 2]);
        // `^a k` leaves the pane: what follows is the list's, a key a pass.
        assert_eq!(on.queue("lm^akjj"), [2, 1, 1, 1, 1]);
        assert!(!on.app.state.pane_focused(), "premise: the list has them");
        let wanted = "abcdefg\x1bhi\x03jklm";
        assert_eq!(read(on, dir, wanted), wanted);
    });
}

/// `Esc` among keys queued for a Claude at work in vim's NORMAL mode is kept
/// from it, and a frame says so before the next key takes that down.
#[test]
fn an_esc_among_queued_keys_is_still_guarded() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = claude(&dir, dir.path(), "working");
        statusline(&mut app, &vim("NORMAL"));
        app.state.flash = None;
        let mut on = Loop::new(app);
        let mut said = Vec::new();
        let passes = on.passes(&typed("jj\x1bkk"), |app| {
            said.push(app.flash_text().is_some_and(|f| f.contains("blocked")));
        });
        assert_eq!((passes, said), (vec![2, 1, 2], vec![false, true, false]));
        end(&mut on.app);
    });
}

/// An `Enter` among them answers the question an agent waits with.
#[test]
fn an_enter_among_queued_keys_answers_an_agents_question() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut on = Loop::new(claude(&dir, dir.path(), "blocked"));
        on.queue("12");
        let status = |app: &App| active(app).reported.as_ref().map(|r| r.status);
        assert_eq!(status(&on.app), Some(AgentActivity::Blocked), "premise");
        assert_eq!(on.queue("1\nx"), [3]);
        assert_ne!(status(&on.app), Some(AgentActivity::Blocked));
        end(&mut on.app);
    });
}

/// Keys behind lines that wait for a shell are counted behind them, each.
#[test]
fn queued_keys_wait_behind_held_lines() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = App::test_app_in_jars(dir.path().to_path_buf(), &dir);
        // With no such terminal, no shell asks for pastes to be marked.
        assert!(app.open_landed_tab_in("env TERM=dumb sh", dir.path()));
        app.set_pane_focus(true);
        eventually("the replay to be read", || {
            app.drain_pane_output();
            tabs(&mut app).active().host.replay_ended()
        });
        let mut on = Loop::new(app);
        on.passes(&[Event::Paste("one\ntwo\n".into())], |_| {});
        let held = |app: &App| app.active_lines_held().map(|held| held.to_string());
        assert_eq!(held(&on.app).as_deref(), Some("2 lines"), "premise");
        on.app.state.flash = None;
        assert_eq!(on.queue(&"x".repeat(200)), [200]);
        assert_eq!(held(&on.app).as_deref(), Some("2 lines and 200 keys"));
        end(&mut on.app);
    });
}

/// Keys queued for a tab that starts are held for its program, then read once
/// and in order.
#[test]
fn queued_keys_wait_for_a_tab_that_starts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), gated_jar(dir.path()), HOLD);
        std::fs::write(dir.path().join("let"), "").unwrap();
        assert!(app.open_pane_tab_in(&reader(dir.path()), dir.path()));
        app.set_pane_focus(true);
        let mut on = Loop::new(app);
        let text = "0123456789".repeat(20);
        assert_eq!(on.queue(&text), [200]);
        assert!(tabs(&mut on.app).active().starting(), "premise: it starts");
        std::fs::write(dir.path().join("go"), "").unwrap();
        // Its tab lands at the next pass: a terminal not yet raw would cut the line.
        eventually("the program to set its terminal", || {
            dir.path().join("read.raw").exists()
        });
        assert_eq!(read(&mut on, dir.path(), &text), text);
        end(&mut on.app);
    });
}
