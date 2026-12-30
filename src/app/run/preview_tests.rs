//! The preview of a pasted image, by keys and clicks in an app whose frames
//! are written out and read back by a terminal of its own.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui_image::picker::{Picker, ProtocolType};

use super::{App, ForegroundExec, RunCtx};
use crate::app::image_ops::{ClipboardCaptureOp, ImageOutcome};
use crate::app::{Effect, state};
use crate::pane::Pane;
use crate::pane::engine::{Engine, TerminalScreen};
use crate::pane::engine_ghostty::GhosttyEngine;
use crate::pane::tabs::{PaneTabs, TabEntry, TabInfo};
use crate::term_out::{TermOut, handed_over};

mod kept;
mod sent;

/// What Kitty draws a cell of an image over.
const KITTY_CELL: char = '\u{10EEEE}';
/// What stands for a cell iTerm2 painted, in [`Spyc::paint`].
const PAINTED: char = '\u{2592}';

/// An app with an agent's tab, and the terminal its frames reach.
struct Spyc {
    app: App,
    terminal: crate::Tui,
    foreground: ForegroundExec,
    ctx: RunCtx,
    /// What the user sees.
    seen: GhosttyEngine,
    size: (u16, u16),
    /// An image was asked for full-screen since the last frame.
    opening: bool,
    /// What the terminal was sent (`sent::Spyc::sent`).
    sent: String,
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let raster = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(raster)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// Claude Code's screen in a pane of `rows` by `cols`: `prompt` in its box,
/// two lines under it and what it said above, the cursor in the box.
fn agent_screen(rows: u16, cols: u16, prompt: &[&str]) -> String {
    let rule = "\u{2500}".repeat(cols.into());
    let mut bottom = vec![rule.clone()];
    for (n, line) in prompt.iter().enumerate() {
        bottom.push(format!("{} {line}", if n == 0 { '\u{276f}' } else { ' ' }));
    }
    bottom.extend([rule, "  Opus | spyc".into(), "  ? for shortcuts".into()]);
    let top = usize::from(rows) - bottom.len();
    let mut lines: Vec<String> = (0..top).map(|n| format!("said {n}")).collect();
    lines.extend(bottom);
    let row = top + 1 + prompt.len();
    let col = 3 + prompt.last().map_or(0, |l| l.chars().count());
    format!("\x1b[2J\x1b[H{}\x1b[{row};{col}H", lines.join("\r\n"))
}

/// Codex's screen: its prompt has no box, and a blank row on either side.
fn codex_screen(rows: u16, prompt: &[&str]) -> String {
    let mut bottom = vec![String::new()];
    for (n, line) in prompt.iter().enumerate() {
        bottom.push(format!("{} {line}", if n == 0 { '\u{203a}' } else { ' ' }));
    }
    bottom.extend([String::new(), "  ? for shortcuts".into()]);
    let top = usize::from(rows) - bottom.len();
    let mut lines: Vec<String> = (0..top).map(|n| format!("said {n}")).collect();
    lines.extend(bottom);
    format!("\x1b[2J\x1b[H{}", lines.join("\r\n"))
}

/// Set in the copy of this test binary that has a terminal of its own.
const CHILD: &str = "SPYC_TEST_PREVIEW_TERMINAL";

fn a_folder() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// Run `test` in a copy of this binary on a terminal of its own, or, in that
/// copy, say `false`: a repaint asks the terminal for its size, and a test
/// binary may have none.
fn ran_on_its_own_terminal(test: &str) -> bool {
    said_on_its_own_terminal(test).is_some()
}

/// What the terminal of [`ran_on_its_own_terminal`]'s copy was sent; nothing in
/// that copy.
fn said_on_its_own_terminal(test: &str) -> Option<String> {
    use std::io::Read as _;
    if std::env::var_os(CHILD).is_some() {
        return None;
    }
    let pair = crate::fork_lock::openpty_unforked(portable_pty::PtySize::default()).unwrap();
    let mut command = crate::fork_lock::pty_command(std::env::current_exe().unwrap());
    let path = format!("app::run::preview_tests::{test}");
    command.args(["--exact", &path, "--nocapture", "--test-threads=1"]);
    command.env(CHILD, "1");
    command.cwd(env!("CARGO_MANIFEST_DIR"));
    let mut copy = crate::fork_lock::spawn_on(&*pair.slave, command).unwrap();
    drop(pair.slave);
    let mut said = Vec::new();
    // On Linux a terminal whose last program has ended is read as an error.
    let _ = (pair.master.try_clone_reader().unwrap()).read_to_end(&mut said);
    let ended = copy.wait().unwrap();
    let said = String::from_utf8_lossy(&said).replace('\r', "");
    assert!(ended.success() && said.contains("1 passed"), "{said}");
    println!("{said}");
    Some(said)
}

/// Give this copy's terminal its size.
fn size_terminal((cols, rows): (u16, u16)) {
    let size = rustix::termios::Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let tty = std::fs::File::open("/dev/tty").expect("a terminal of its own");
    rustix::termios::tcsetwinsize(&tty, size).unwrap();
}

/// Run `body` over an app in a state root of its own, its mouse on.
fn with_spyc(protocol: ProtocolType, size: (u16, u16), body: impl FnOnce(&mut Spyc)) {
    let _lock = crate::mouse_test_lock();
    crate::terminal::held_images::another_terminal();
    // Whichever terminal the tests are run from.
    crate::terminal::named::attached(Some(crate::terminal::Named::from_text(
        "TERM=xterm-256color",
    )));
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        crate::set_mouse_capture_for_test(true);
        let mut spyc = Spyc::new(tmp.path(), protocol, size);
        body(&mut spyc);
        crate::set_mouse_capture_for_test(false);
    });
}

impl Spyc {
    fn new(cwd: &Path, protocol: ProtocolType, size: (u16, u16)) -> Self {
        size_terminal(size);
        let mut app = App::test_app(cwd.to_path_buf());
        app.view.term_size = size;
        app.state.active_project_mut().pane.pane_height_pct = 60;
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(protocol);
        app.runtime.picker = Some(picker);
        let terminal = Terminal::new(CrosstermBackend::new(TermOut::default())).unwrap();
        let foreground = ForegroundExec {
            park: std::sync::Arc::default(),
            acked: std::sync::Arc::default(),
            reader_done: std::sync::Arc::default(),
            reader: std::thread::current(),
        };
        let mut spyc = Self {
            app,
            terminal,
            foreground,
            ctx: RunCtx::for_test(),
            seen: GhosttyEngine::new(size.1, size.0, 0),
            size,
            opening: false,
            sent: String::new(),
        };
        spyc.open_tab(cwd, "claude");
        spyc.app.state.active_project_mut().focus = state::Focus::Pane;
        spyc.frame();
        spyc.says(&[""]);
        spyc
    }

    /// A tab whose program prints what it is sent, as `agent`.
    fn open_tab(&mut self, cwd: &Path, agent: &str) {
        let wake = self.app.make_pane_wake();
        let context = self.app.view.project().context_path.clone();
        let program = "/bin/sh -c 'stty raw -echo; printf ready; exec cat'";
        let pane = Pane::spawn(program, 24, 80, cwd, &context, wake).unwrap();
        let entry = TabEntry::new(pane, TabInfo::new(agent, cwd));
        let project = self.app.runtime.project_mut();
        match project.pane_tabs.as_mut() {
            Some(tabs) => tabs.push(entry),
            None => project.pane_tabs = Some(PaneTabs::new(entry)),
        }
        self.until_pane_shows("ready");
    }

    /// Codex is the agent, its screen drawn before anything is pasted.
    fn becomes_codex(&mut self) {
        self.tabs().active_info_mut().command = "codex".into();
        self.says(&[""]);
    }

    fn tabs(&mut self) -> &mut PaneTabs {
        self.app.runtime.project_mut().pane_tabs.as_mut().unwrap()
    }

    /// Have the pane's program print `bytes`, once its input queue has the room:
    /// a refused write has had none of them taken.
    fn print(&mut self, bytes: &[u8]) {
        let mut patience = crate::patience::Patience::new("room in the pane's input queue");
        while let Err(e) = self.tabs().active_mut().send_bytes(bytes) {
            let io = e.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
            assert_eq!(io, Some(std::io::ErrorKind::WouldBlock), "{e:#}");
            self.tabs().active_mut().drain_output();
            patience.tick(String::new);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn until_pane_shows(&mut self, text: &str) {
        let mut patience = crate::patience::Patience::new("the pane's program to print");
        loop {
            self.tabs().active_mut().drain_output();
            let lines = self.tabs().active().visible_lines();
            if lines.iter().any(|l| l.contains(text)) {
                return;
            }
            patience.tick(|| lines.join("\n"));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn pane(&self) -> Rect {
        let (cols, rows) = self.size;
        let layout = self.app.frame_layout(Rect::new(0, 0, cols, rows));
        layout.pane.expect("the pane is open")
    }

    /// The agent draws its screen with `prompt` in its box.
    fn says(&mut self, prompt: &[&str]) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pane = self.pane();
        // Its first line numbers the screen, which tells it from the last.
        let mark = format!("screen {n}.");
        let codex = self.tabs().active_info().agent().name() == "codex";
        let screen = if codex {
            codex_screen(pane.height, prompt)
        } else {
            agent_screen(pane.height, pane.width, prompt)
        };
        let screen = format!("{screen}\x1b7\x1b[H{mark}\x1b8");
        self.print(screen.as_bytes());
        self.until_pane_shows(&mark);
        self.frame();
    }

    /// Press a key and do what it asks, but for reading this machine's
    /// clipboard: what it asked is given back.
    fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Option<ClipboardCaptureOp> {
        let effects = self.app.handle_key(KeyEvent::new(code, modifiers)).unwrap();
        self.run(effects)
    }

    fn run(&mut self, effects: Vec<Effect>) -> Option<ClipboardCaptureOp> {
        let mut capture = None;
        let mut rest = Vec::new();
        for effect in effects {
            match effect {
                Effect::CaptureClipboardImage(op) => capture = Some(op),
                other => {
                    self.opening |= matches!(other, Effect::ShowImageBytes(_));
                    rest.push(other);
                }
            }
        }
        self.app
            .run_effects(rest, &mut self.terminal, &self.foreground);
        capture
    }

    fn chord(&mut self, c: char) {
        self.press(KeyCode::Char('a'), KeyModifiers::CONTROL);
        self.press(KeyCode::Char(c), KeyModifiers::NONE);
    }

    /// Paste an image, `^v`, with `clipboard` as what spyc's worker reads.
    fn paste(&mut self, clipboard: Vec<u8>) {
        let asked = self.press_paste();
        self.land(asked, clipboard);
    }

    /// `^v` alone: what it asks spyc's worker to read.
    fn press_paste(&mut self) -> ClipboardCaptureOp {
        self.press(KeyCode::Char('v'), KeyModifiers::CONTROL)
            .expect("the paste key is captured")
    }

    /// The worker is done with what a paste asked: it read `clipboard`.
    fn land(&mut self, asked: ClipboardCaptureOp, clipboard: Vec<u8>) {
        let read = image::load_from_memory(&clipboard).unwrap();
        self.app.file_image_outcome(ImageOutcome::Captured {
            tab_id: asked.tab_id,
            epoch: asked.epoch,
            paste: asked.paste,
            others: asked.others,
            encoded: clipboard,
            dims: (read.width(), read.height()),
        });
        self.frame();
    }

    /// The size of the image a click on the preview opens, closed again.
    fn previewed(&mut self) -> (u32, u32) {
        let shown = self
            .preview()
            .unwrap_or_else(|| panic!("no preview:\n{}", self.screen()));
        self.click(shown.x, shown.y);
        self.frame();
        let opened = self.app.view.image_view.as_ref().expect("a click opens it");
        let dims = opened.dims;
        self.press(KeyCode::Char('q'), KeyModifiers::NONE);
        self.frame();
        dims
    }

    /// Land what the workers bring, as the loop does until none is at work,
    /// then draw. What the terminal was sent for the last frame.
    fn frame(&mut self) -> String {
        let mut patience = crate::patience::Patience::new("the workers to be done");
        loop {
            self.app
                .drain_landed_work(&mut self.ctx, &mut self.terminal, &self.foreground);
            // A worker no longer cooks a moment before what it made lands.
            let owed = self.app.view.paste_previews.is_building()
                || self.opening && self.app.view.image_view.is_none();
            if !owed && !self.app.runtime.cooking.any() {
                break;
            }
            patience.tick(String::new);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.opening = false;
        self.ctx.draw.mark(2);
        self.draw()
    }

    /// Draw if the loop would: what the terminal was sent.
    fn draw(&mut self) -> String {
        let clear = self.app.step_pager_repaint().1;
        let handed = handed_over(|| {
            let now = self.ctx.last_refresh;
            self.app
                .render_frame(
                    &mut self.terminal,
                    &self.foreground,
                    clear,
                    false,
                    now,
                    &mut self.ctx,
                )
                .unwrap();
        });
        let bytes = handed.concat();
        self.seen.process(&bytes);
        let sent = String::from_utf8(bytes).unwrap();
        self.sent.push_str(&sent);
        sent
    }

    /// The terminal at another size, as its resize event leaves it.
    fn resize(&mut self, size: (u16, u16)) {
        self.size = size;
        size_terminal(size);
        self.app.view.term_size = size;
        let area = Rect::new(0, 0, size.0, size.1);
        self.terminal.resize(area).unwrap();
        self.seen = GhosttyEngine::new(size.1, size.0, 0);
        self.frame();
    }

    fn rows(&self) -> Vec<Vec<char>> {
        let screen = self.seen.screen();
        let mut text = String::new();
        (0..self.size.1)
            .map(|row| {
                (0..self.size.0)
                    .map(|col| {
                        text.clear();
                        screen.cell_text(row, col, &mut text);
                        text.chars().next().unwrap_or(' ')
                    })
                    .collect()
            })
            .collect()
    }

    fn screen(&self) -> String {
        let rows = self.rows();
        let row = |r: &Vec<char>| r.iter().collect::<String>().trim_end().to_string();
        rows.iter().map(row).collect::<Vec<_>>().join("\n")
    }

    /// The preview's box on the terminal: its corners, in the pane.
    fn preview(&self) -> Option<Rect> {
        let rows = self.rows();
        let pane = self.pane();
        let right = usize::from(pane.right()) - 1;
        let edge =
            |corner: char| (pane.y..pane.bottom()).find(|&y| rows[usize::from(y)][right] == corner);
        let (top, bottom) = (edge('\u{2510}')?, edge('\u{2518}')?);
        let left = rows[usize::from(bottom)]
            .iter()
            .rposition(|&c| c == '\u{2514}')?;
        Some(Rect::new(
            left as u16,
            top,
            (right + 1 - left) as u16,
            bottom + 1 - top,
        ))
    }

    fn count(&self, what: char) -> usize {
        self.rows().iter().flatten().filter(|&&c| c == what).count()
    }

    fn click(&mut self, column: u16, row: u16) {
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let effects = self.app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
            self.run(effects);
        }
    }
}

const WIDE: (u16, u16) = (120, 40);

#[test]
fn a_pasted_image_shows_above_the_prompt_in_the_panes_corner() {
    if ran_on_its_own_terminal("a_pasted_image_shows_above_the_prompt_in_the_panes_corner") {
        return;
    }
    for size in [(80, 24), WIDE, (200, 50)] {
        with_spyc(ProtocolType::Kitty, size, |spyc| {
            spyc.paste(png(800, 400));
            let seen = spyc.screen();
            println!("{}x{}\n{seen}", size.0, size.1);
            let shown = spyc
                .preview()
                .unwrap_or_else(|| panic!("no preview:\n{seen}"));
            let pane = spyc.pane();
            assert_eq!(shown.right(), pane.right(), "{seen}");
            // Its box's top rule is five rows up.
            assert_eq!(shown.bottom(), pane.bottom() - 5, "{seen}");
            assert!((16..=40).contains(&shown.width), "{shown:?}");
            assert!((5..=12).contains(&shown.height), "{shown:?}");
            let of_image = |row: &Vec<char>| row.iter().filter(|&&c| c == KITTY_CELL).count();
            let rows: Vec<usize> = (spyc.rows().iter().map(of_image))
                .filter(|&n| n > 0)
                .collect();
            let wide = *rows.first().unwrap_or_else(|| panic!("no image:\n{seen}"));
            assert!(rows.iter().all(|&n| n == wide), "{rows:?}");
            // Two to one in pixels is four to one in cells of 10 by 20, and it
            // fills the box one way.
            assert!((4 * rows.len()).abs_diff(wide) < 4, "{rows:?}");
            let inside = (usize::from(shown.width) - 2, usize::from(shown.height) - 2);
            assert!(wide == inside.0 || rows.len() == inside.1, "{rows:?}");
        });
    }
}

#[test]
fn several_unsent_images_show_the_newest_and_how_many() {
    if ran_on_its_own_terminal("several_unsent_images_show_the_newest_and_how_many") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        assert!(!spyc.screen().contains("of 1"), "{}", spyc.screen());
        spyc.paste(png(300, 600));
        assert!(spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
    });
}

#[test]
fn the_preview_goes_with_the_message_and_leaves_no_cell() {
    if ran_on_its_own_terminal("the_preview_goes_with_the_message_and_leaves_no_cell") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.says(&["look [Image #1]"]);
        let before = spyc.screen();
        spyc.paste(png(800, 400));
        assert!(spyc.count(KITTY_CELL) > 0, "{}", spyc.screen());
        spyc.press(KeyCode::Enter, KeyModifiers::NONE);
        spyc.frame();
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
        // All but the flash of the capture is as it was.
        let body = |s: &str| s.lines().skip(1).map(str::to_owned).collect::<Vec<_>>();
        let (was, is) = (body(&before), body(&spyc.screen()));
        let pane = usize::from(spyc.pane().y) - 1;
        assert_eq!(was[pane..was.len() - 1], is[pane..is.len() - 1]);
    });
}

/// iTerm2 paints over cells that spyc then skips: when the preview goes, each
/// of them must be written.
#[test]
fn iterm2s_image_is_written_over_when_the_preview_goes() {
    if ran_on_its_own_terminal("iterm2s_image_is_written_over_when_the_preview_goes") {
        return;
    }
    with_spyc(ProtocolType::Iterm2, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        let shown = spyc
            .preview()
            .unwrap_or_else(|| panic!("{}", spyc.screen()));
        for y in shown.top() + 1..shown.bottom() - 1 {
            let (x, wide) = (shown.x + 2, usize::from(shown.width) - 2);
            let paint = format!("\x1b[{};{x}H{}", y + 1, PAINTED.to_string().repeat(wide));
            spyc.seen.process(paint.as_bytes());
        }
        assert!(spyc.count(PAINTED) > 0);
        spyc.press(KeyCode::Enter, KeyModifiers::NONE);
        let sent = spyc.frame();
        assert_eq!(spyc.count(PAINTED), 0, "{}", spyc.screen());
        assert!(!sent.contains("1337;File"), "sent again as it went");
    });
}

/// iTerm2 drops an image sent inside a synchronized update.
#[test]
fn only_the_frame_that_sends_iterm2_the_image_has_no_sync_wrap() {
    if ran_on_its_own_terminal("only_the_frame_that_sends_iterm2_the_image_has_no_sync_wrap") {
        return;
    }
    with_spyc(ProtocolType::Iterm2, WIDE, |spyc| {
        let tab_id = spyc.tabs().active_info().id.clone();
        spyc.app.file_image_outcome(ImageOutcome::Captured {
            tab_id,
            epoch: 0,
            paste: 0,
            others: None,
            encoded: png(800, 400),
            dims: (800, 400),
        });
        let sent = spyc.frame();
        assert_eq!(sent.matches("1337;File").count(), 1);
        assert!(!sent.contains("\x1b[?2026"), "the image was in a sync wrap");
        let next = spyc.frame();
        assert!(!next.contains("1337;File"), "sent twice");
        assert!(next.contains("\x1b[?2026h"), "{next:?}");
    });
}

#[test]
fn ten_keys_typed_send_no_image_again_and_an_idle_pane_draws_nothing() {
    if ran_on_its_own_terminal("ten_keys_typed_send_no_image_again_and_an_idle_pane_draws_nothing")
    {
        return;
    }
    for protocol in [
        ProtocolType::Kitty,
        ProtocolType::Iterm2,
        ProtocolType::Halfblocks,
    ] {
        with_spyc(protocol, WIDE, |spyc| {
            let typed = |spyc: &mut Spyc| {
                spyc.frame();
                let mut sent = String::new();
                for c in "abcdefghij".chars() {
                    spyc.press(KeyCode::Char(c), KeyModifiers::NONE);
                    spyc.until_pane_shows(&c.to_string());
                    sent.push_str(&spyc.frame());
                }
                sent
            };
            let without = typed(spyc);
            spyc.says(&[""]);
            spyc.paste(png(800, 400));
            assert!(spyc.preview().is_some(), "{}", spyc.screen());
            let with = typed(spyc);
            println!(
                "{protocol:?}: ten keys {} bytes without, {} with",
                without.len(),
                with.len()
            );
            assert!(!with.contains("\x1b_G"), "Kitty's image again");
            assert!(!with.contains(KITTY_CELL), "Kitty's cells again");
            assert!(!with.contains("1337;File"), "iTerm2's image again");
            assert!(!with.contains('\u{2580}'), "the half blocks again");
            // Nothing landed and nothing is owed: the loop draws no frame.
            spyc.app
                .drain_landed_work(&mut spyc.ctx, &mut spyc.terminal, &spyc.foreground);
            assert!(!spyc.ctx.draw.is_dirty());
            assert_eq!(spyc.draw(), "");
        });
    }
}

#[test]
fn the_preview_is_its_tabs_own_and_gives_way_to_what_is_over_the_pane() {
    if ran_on_its_own_terminal("the_preview_is_its_tabs_own_and_gives_way_to_what_is_over_the_pane")
    {
        return;
    }
    for protocol in [ProtocolType::Kitty, ProtocolType::Halfblocks] {
        with_spyc(protocol, WIDE, |spyc| {
            let cwd = spyc.app.state.active_project().left.listing.dir.clone();
            spyc.print("an old line\r\n".repeat(90).as_bytes());
            spyc.says(&[""]);
            spyc.paste(png(800, 400));
            assert!(spyc.preview().is_some(), "{}", spyc.screen());
            spyc.open_tab(&cwd, "claude");
            let gone = |spyc: &mut Spyc, why: &str| {
                spyc.frame();
                assert_eq!(spyc.count(KITTY_CELL), 0, "{why}:\n{}", spyc.screen());
                assert!(!spyc.screen().contains('\u{2580}'), "{why}");
                assert!(spyc.preview().is_none(), "{why}:\n{}", spyc.screen());
            };
            let back = |spyc: &mut Spyc, why: &str| {
                spyc.frame();
                assert!(spyc.preview().is_some(), "{why}:\n{}", spyc.screen());
            };
            gone(spyc, "another tab in front");
            spyc.chord('1');
            back(spyc, "its tab in front again");
            // What `^a v` does once its wait for late output is over.
            spyc.app.mount_terminal_scrollback();
            assert!(spyc.app.view.project().scroll_pager.is_some(), "premise");
            gone(spyc, "scrolled back");
            spyc.press(KeyCode::Esc, KeyModifiers::NONE);
            back(spyc, "the scrollback closed");
            spyc.chord('g');
            spyc.frame();
            assert_eq!(spyc.count(KITTY_CELL), 0, "the gallery is over it");
            spyc.press(KeyCode::Esc, KeyModifiers::NONE);
            back(spyc, "the gallery closed");
            spyc.chord('z');
            back(spyc, "the pane zoomed");
            spyc.chord('z');
            back(spyc, "and not zoomed");
        });
    }
}

#[test]
fn the_preview_follows_a_resize_and_leaves_a_pane_too_small() {
    if ran_on_its_own_terminal("the_preview_follows_a_resize_and_leaves_a_pane_too_small") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        let was = spyc.preview().expect("a preview");
        spyc.resize((200, 50));
        spyc.says(&[""]);
        let is = spyc
            .preview()
            .unwrap_or_else(|| panic!("{}", spyc.screen()));
        assert!(is.width > was.width, "{was:?} {is:?}");
        assert_eq!(is.right(), spyc.pane().right());
        spyc.resize((60, 12));
        spyc.says(&[""]);
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
    });
}

/// A clear drops the image, but in the few terminals known to keep it
/// (`sent`): the frame after it sends the preview's again.
#[test]
fn a_cleared_screen_gets_the_image_again() {
    if ran_on_its_own_terminal("a_cleared_screen_gets_the_image_again") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        spyc.app.view.needs_full_repaint = true;
        let sent = spyc.frame();
        assert!(sent.contains("\x1b[2J"), "premise: a clear");
        assert!(!sent.contains("\x1b[6n"));
        assert!(sent.contains("\x1b_G"), "no image after a clear");
        assert!(spyc.preview().is_some());
    });
    with_spyc(ProtocolType::Iterm2, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        spyc.app.view.needs_full_repaint = true;
        let sent = spyc.frame();
        assert!(sent.contains("\x1b[2J"), "premise: a clear");
        assert_eq!(sent.matches("1337;File").count(), 1);
        assert!(!sent.contains("\x1b[?2026"), "the image was in a sync wrap");
    });
}

/// With the capture off there is no image, and turned off later, none shown.
#[test]
fn the_setting_that_turns_the_capture_off_hides_the_preview() {
    if ran_on_its_own_terminal("the_setting_that_turns_the_capture_off_hides_the_preview") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
        let config = &mut spyc.app.state.active_project_mut().config;
        config.pane.preview_pasted_images = false;
        spyc.frame();
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
        let asked = spyc.press(KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert!(asked.is_none());
    });
}

/// A click on the preview opens the image as `Enter` in the gallery does, and
/// reaches nothing under it. One beside it goes to the pane, as ever.
#[test]
fn a_click_on_the_preview_opens_the_image_and_one_beside_it_does_not() {
    if ran_on_its_own_terminal("a_click_on_the_preview_opens_the_image_and_one_beside_it_does_not")
    {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        spyc.paste(png(300, 600));
        let shown = spyc
            .preview()
            .unwrap_or_else(|| panic!("{}", spyc.screen()));
        let beside = [
            (shown.x - 1, shown.y),
            (shown.x, shown.y - 1),
            (shown.x, shown.bottom()),
        ];
        for (x, y) in beside {
            spyc.app.state.active_project_mut().focus = state::Focus::FileList;
            spyc.click(x, y);
            spyc.frame();
            assert!(spyc.app.view.image_view.is_none(), "{x},{y}");
            assert!(spyc.app.state.pane_focused(), "{x},{y}");
        }
        let corners = [(shown.x, shown.y), (shown.right() - 1, shown.bottom() - 1)];
        for (x, y) in corners {
            spyc.app.state.active_project_mut().focus = state::Focus::FileList;
            spyc.click(x, y);
            spyc.frame();
            let opened = spyc.app.view.image_view.as_ref();
            let opened = opened.unwrap_or_else(|| panic!("{x},{y} opened nothing"));
            assert_eq!(opened.dims, (300, 600), "the newest");
            assert!(opened.origin.label().contains("pasted image 2"));
            assert!(!spyc.app.state.pane_focused(), "the click went on");
            spyc.press(KeyCode::Char('q'), KeyModifiers::NONE);
            spyc.frame();
            assert!(spyc.preview().is_some(), "{}", spyc.screen());
        }
    });
}

/// An `Enter` with a modifier key is a new line in the message, not its end.
#[test]
fn a_new_line_in_the_message_keeps_the_preview() {
    if ran_on_its_own_terminal("a_new_line_in_the_message_keeps_the_preview") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        for modifier in [
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL,
        ] {
            spyc.press(KeyCode::Enter, modifier);
            spyc.says(&["first", "second"]);
            assert!(spyc.preview().is_some(), "{modifier}:\n{}", spyc.screen());
        }
        spyc.press(KeyCode::Enter, KeyModifiers::NONE);
        spyc.frame();
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
    });
}

/// Claude Code's label for an image, once seen in a message shown whole, says
/// when the image is taken out of it, and put back.
#[test]
fn an_image_taken_out_of_the_message_takes_its_preview_along() {
    if ran_on_its_own_terminal("an_image_taken_out_of_the_message_takes_its_preview_along") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        spyc.says(&["look [Image #1]"]);
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
        spyc.paste(png(300, 600));
        spyc.says(&["look [Image #1] [Image #2]"]);
        assert!(spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        let both = spyc.preview();
        spyc.says(&["look [Image #1]"]);
        assert!(!spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        assert_eq!(spyc.previewed(), (800, 400));
        spyc.says(&["look"]);
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
        assert_eq!(spyc.count(KITTY_CELL), 0);
        spyc.says(&["look [Image #1] [Image", "#2]"]);
        assert!(spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        assert_eq!(spyc.preview(), both.map(|b| Rect { y: b.y - 1, ..b }));
    });
}

/// Codex numbers the images left again when one is taken out, so a number says
/// nothing of which it was. A message with none left has no image.
#[test]
fn codexs_images_are_out_of_the_message_once_it_names_none() {
    if ran_on_its_own_terminal("codexs_images_are_out_of_the_message_once_it_names_none") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.becomes_codex();
        spyc.paste(png(800, 400));
        spyc.says(&["[Image #1]"]);
        spyc.paste(png(300, 600));
        spyc.says(&["[Image #1] [Image #2]"]);
        spyc.says(&["[Image #1]"]);
        assert!(spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        spyc.says(&["none"]);
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
        // The next one is the first again, and is not one of those two.
        spyc.paste(png(500, 500));
        spyc.says(&["[Image #1]"]);
        assert!(!spyc.screen().contains(" of "), "{}", spyc.screen());
        assert_eq!(spyc.previewed(), (500, 500));
        spyc.says(&["none"]);
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
    });
}

/// Codex shows an empty line of a message as it does the one under it.
#[test]
fn an_empty_line_in_codexs_message_does_not_end_the_preview() {
    if ran_on_its_own_terminal("an_empty_line_in_codexs_message_does_not_end_the_preview") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.becomes_codex();
        spyc.paste(png(800, 400));
        spyc.says(&["[Image #1]"]);
        spyc.says(&["a", "", "[Image #1]"]);
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
    });
}

/// The agent may show an image's label before spyc has read the image, and the
/// next paste come meanwhile.
#[test]
fn two_quick_pastes_get_their_own_labels() {
    if ran_on_its_own_terminal("two_quick_pastes_get_their_own_labels") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        let first = spyc.press_paste();
        spyc.says(&["[Image #1]"]);
        let second = spyc.press_paste();
        spyc.land(first, png(800, 400));
        spyc.says(&["[Image #1] [Image #2]"]);
        spyc.land(second, png(300, 600));
        assert!(spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        spyc.says(&["[Image #1]"]);
        assert!(!spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        assert_eq!(spyc.previewed(), (800, 400));
    });
}

/// Where the prompt can't be found and the lowest eight rows stay free, a
/// small pane still has a small preview.
#[test]
fn a_small_pane_with_no_prompt_to_find_has_a_small_preview() {
    if ran_on_its_own_terminal("a_small_pane_with_no_prompt_to_find_has_a_small_preview") {
        return;
    }
    with_spyc(ProtocolType::Kitty, (80, 24), |spyc| {
        spyc.print(b"\x1b[2J\x1b[Hno prompt here");
        spyc.until_pane_shows("no prompt here");
        spyc.paste(png(300, 600));
        let shown = spyc
            .preview()
            .unwrap_or_else(|| panic!("{}", spyc.screen()));
        assert_eq!(shown.bottom(), spyc.pane().bottom() - 8);
    });
}

/// A restart puts a new tab in the old one's place, whose images go with it.
#[test]
fn a_restarted_tab_leaves_no_image_behind() {
    if ran_on_its_own_terminal("a_restarted_tab_leaves_no_image_behind") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        let cwd = spyc.app.state.active_project().left.listing.dir.clone();
        assert!(spyc.app.spawn_agent_into_tab(0, "/bin/cat", &cwd, None));
        spyc.frame();
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
        let pane = &spyc.app.state.active_project().pane;
        assert!(pane.pending_images.is_empty());
    });
}

/// What isn't sure ends nothing: a long message, which an agent may show in
/// part, a label never seen, or one of an image spyc has no copy of.
#[test]
fn a_label_that_may_only_be_out_of_sight_keeps_the_preview() {
    if ran_on_its_own_terminal("a_label_that_may_only_be_out_of_sight_keeps_the_preview") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        spyc.says(&["no label yet"]);
        assert!(spyc.preview().is_some(), "never seen:\n{}", spyc.screen());
        spyc.says(&["[Image #1]"]);
        spyc.says(&["one", "two", "three"]);
        assert!(spyc.preview().is_some(), "a long one:\n{}", spyc.screen());
    });
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.says(&["[Image #4]"]);
        spyc.paste(png(800, 400));
        spyc.says(&["[Image #4] [Image #5]"]);
        spyc.says(&["[Image #5]"]);
        assert!(spyc.preview().is_some(), "another's:\n{}", spyc.screen());
        spyc.says(&["[Image #4]"]);
        assert!(spyc.preview().is_none(), "its own:\n{}", spyc.screen());
    });
}

/// A large image takes longer to read than the one pasted after it, which is
/// the newest all the same.
#[test]
fn a_paste_read_after_the_next_one_stays_before_it() {
    if ran_on_its_own_terminal("a_paste_read_after_the_next_one_stays_before_it") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        let first = spyc.press_paste();
        spyc.says(&["[Image #1]"]);
        let second = spyc.press_paste();
        spyc.says(&["[Image #1] [Image #2]"]);
        spyc.land(second, png(300, 600));
        spyc.land(first, png(800, 400));
        assert!(spyc.screen().contains("2 of 2"), "{}", spyc.screen());
        assert_eq!(spyc.previewed(), (300, 600));
        spyc.says(&["[Image #1]"]);
        assert_eq!(spyc.previewed(), (800, 400));
    });
}

/// The agent names the first of two quick pastes while spyc has only read the
/// second.
#[test]
fn a_label_is_not_the_next_images_while_its_own_is_being_read() {
    if ran_on_its_own_terminal("a_label_is_not_the_next_images_while_its_own_is_being_read") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        let first = spyc.press_paste();
        let second = spyc.press_paste();
        spyc.land(second, png(300, 600));
        spyc.says(&["[Image #1]"]);
        spyc.land(first, png(800, 400));
        spyc.says(&["[Image #1] [Image #2]"]);
        assert_eq!(spyc.previewed(), (300, 600));
        spyc.says(&["[Image #1]"]);
        assert_eq!(spyc.previewed(), (800, 400));
    });
}

/// A key and a click can come between two frames: what was clicked is the image
/// that was drawn there, not one of the tab that is in front since.
#[test]
fn a_click_on_a_preview_that_was_left_opens_no_other_image() {
    if ran_on_its_own_terminal("a_click_on_a_preview_that_was_left_opens_no_other_image") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        let cwd = spyc.app.state.active_project().left.listing.dir.clone();
        spyc.paste(png(800, 400));
        spyc.open_tab(&cwd, "claude");
        spyc.frame();
        spyc.says(&[""]);
        spyc.paste(png(300, 600));
        let shown = spyc.preview().expect("a preview");
        spyc.chord('1');
        spyc.click(shown.x, shown.y);
        assert!(!spyc.opening, "another tab's image");
    });
}

/// Each project has its tab, and each tab its own first image.
#[test]
fn two_projects_have_their_own_previews() {
    if ran_on_its_own_terminal("two_projects_have_their_own_previews") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        let x = spyc.app.state.active;
        spyc.paste(png(800, 400));
        let home = a_folder();
        let y = spyc.app.add_test_project(home.path());
        spyc.app.make_active(y);
        spyc.app.state.active_project_mut().pane.pane_height_pct = 60;
        spyc.frame();
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
        spyc.open_tab(home.path(), "claude");
        spyc.app.state.active_project_mut().focus = state::Focus::Pane;
        spyc.frame();
        spyc.says(&[""]);
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
        spyc.paste(png(300, 600));
        assert_eq!(spyc.previewed(), (300, 600));
        spyc.app.make_active(x);
        spyc.frame();
        assert_eq!(spyc.previewed(), (800, 400));
    });
}

/// Brings something over the pane.
type Open = fn(&mut Spyc);

/// What iTerm2 and Sixel paint stays until each of its cells is written, so
/// whatever comes over the pane has all of them written first.
#[test]
fn what_comes_over_the_pane_leaves_none_of_the_image() {
    if ran_on_its_own_terminal("what_comes_over_the_pane_leaves_none_of_the_image") {
        return;
    }
    for protocol in [
        ProtocolType::Iterm2,
        ProtocolType::Sixel,
        ProtocolType::Kitty,
    ] {
        with_spyc(protocol, WIDE, |spyc| {
            spyc.paste(png(800, 400));
            let shown = spyc.preview().expect("a preview");
            let paint = |spyc: &mut Spyc| {
                if protocol == ProtocolType::Kitty {
                    return;
                }
                let image = spyc.app.view.paste_previews.shown().unwrap();
                let area = spyc.app.view.paste_previews.cells(image).unwrap().area;
                let left = shown.x + 1 + (shown.width - 2 - area.width) / 2;
                let top = shown.y + 1 + (shown.height - 2 - area.height) / 2;
                for y in top..top + area.height {
                    let row = PAINTED.to_string().repeat(area.width.into());
                    let row = format!("\x1b[{};{}H{row}", y + 1, left + 1);
                    spyc.seen.process(row.as_bytes());
                }
            };
            let left = |spyc: &Spyc| spyc.count(PAINTED) + spyc.count(KITTY_CELL);
            let opened: [(&str, Open); 6] = [
                ("the keys that go on", |s| {
                    s.press(KeyCode::Char('a'), KeyModifiers::CONTROL);
                    let due = s.ctx.last_refresh;
                    s.app.view.chord_hint_due = Some(due);
                    s.app.settle_chord_hint(due, &mut s.ctx);
                    assert!(s.app.view.chord_hint.is_some(), "premise");
                }),
                ("the help", |s| {
                    s.app.open_help();
                }),
                ("the pane hidden", |s| {
                    s.app.state.active_project_mut().pane.pane_hidden = true;
                }),
                ("a question in a box", |s| {
                    s.app.state.mode = crate::app::Mode::Prompting(crate::app::Prompt::simple(
                        crate::app::PromptKind::OlderUpgrade,
                        "an older one?",
                    ));
                }),
                ("quick select", |s| {
                    s.print(b"\x1b[2;1Hhttps://example.com/a");
                    s.until_pane_shows("example.com");
                    s.frame();
                    s.press(KeyCode::Char('a'), KeyModifiers::CONTROL);
                    s.press(KeyCode::Char('u'), KeyModifiers::NONE);
                }),
                ("the image let go", |s| {
                    s.app.state.active_project_mut().pane.pending_images.clear();
                }),
            ];
            for (what, open) in opened {
                paint(spyc);
                assert!(left(spyc) > 0, "premise");
                open(spyc);
                let sent = spyc.frame();
                println!("{protocol:?} {what}\n{}", spyc.screen());
                assert_eq!(left(spyc), 0, "{what}:\n{}", spyc.screen());
                assert!(!sent.contains("1337;File"), "{what}");
                spyc.app.clear_chord_hint();
                spyc.press(KeyCode::Esc, KeyModifiers::NONE);
                spyc.app.state.mode = crate::app::Mode::Normal;
                spyc.app.state.active_project_mut().pane.pane_hidden = false;
                spyc.app.state.active_project_mut().focus = state::Focus::Pane;
                spyc.frame();
                if what != "the image let go" {
                    assert_eq!(spyc.preview(), Some(shown), "{what}:\n{}", spyc.screen());
                }
            }
        });
    }
}

/// Only a left click is the preview's.
#[test]
fn a_wheel_and_a_right_click_on_the_preview_go_where_they_went() {
    if ran_on_its_own_terminal("a_wheel_and_a_right_click_on_the_preview_go_where_they_went") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        let shown = spyc.preview().expect("a preview");
        // Its program takes the wheel.
        spyc.print(b"\x1b[?1000h\x1b[?1006h\x1b[2;1Hwheel");
        spyc.until_pane_shows("wheel");
        spyc.frame();
        let mut said = Vec::new();
        // The first menu of all is noted down as seen.
        for there in [true, true, false] {
            if !there {
                spyc.press(KeyCode::Enter, KeyModifiers::NONE);
                spyc.frame();
            }
            assert_eq!(spyc.preview().is_some(), there, "{}", spyc.screen());
            for kind in [
                MouseEventKind::Down(MouseButton::Right),
                MouseEventKind::ScrollUp,
            ] {
                let effects = spyc.app.handle_mouse(MouseEvent {
                    kind,
                    column: shown.x + 2,
                    row: shown.y + 1,
                    modifiers: KeyModifiers::NONE,
                });
                assert!(spyc.app.view.image_view.is_none(), "{kind:?}");
                let menu = spyc.app.view.chord_hint.is_some();
                let scrolled = spyc.app.view.project().scroll_pager.is_some();
                said.push(format!("{effects:?} {menu} {scrolled}"));
                spyc.press(KeyCode::Esc, KeyModifiers::NONE);
                spyc.frame();
            }
        }
        println!("{said:#?}");
        assert!(said[2].contains("true"), "premise: a right click's menu");
        assert!(said[3].contains("SendToPane"), "premise: the agent's wheel");
        assert_eq!(said[2..4], said[4..]);
    });
}

/// A file cut short, and one of more pixels than spyc decodes.
#[test]
fn an_image_that_cannot_be_read_has_no_preview_and_is_tried_once() {
    if ran_on_its_own_terminal("an_image_that_cannot_be_read_has_no_preview_and_is_tried_once") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        let mut cut = png(800, 400);
        cut.truncate(200);
        // 16,000 by 16,000 pixels, by its header alone.
        let mut huge = png(8, 8);
        huge[16..24].copy_from_slice(&[0, 0, 0x3e, 0x80, 0, 0, 0x3e, 0x80]);
        for bytes in [cut, huge] {
            let asked = spyc.press_paste();
            spyc.app.file_image_outcome(ImageOutcome::Captured {
                tab_id: asked.tab_id,
                epoch: asked.epoch,
                paste: asked.paste,
                others: asked.others,
                encoded: bytes,
                dims: (800, 400),
            });
            spyc.frame();
            assert!(spyc.preview().is_none(), "{}", spyc.screen());
            spyc.app.kick_paste_preview();
            assert!(!spyc.app.view.paste_previews.is_building(), "tried again");
        }
        spyc.paste(png(800, 400));
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
    });
}

/// A message that quotes a label keeps the preview of the image pasted into it.
#[test]
fn a_number_the_user_wrote_is_not_the_images() {
    if ran_on_its_own_terminal("a_number_the_user_wrote_is_not_the_images") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.says(&["as in [Image #1]:"]);
        spyc.paste(png(800, 400));
        spyc.says(&["as in [Image #1]: [Image #2]"]);
        spyc.says(&["as in: [Image #2]"]);
        assert_eq!(spyc.previewed(), (800, 400));
        spyc.says(&["as in:"]);
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
    });
    // The agent gives it the number that the user wrote.
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.says(&["as in [Image #1]:"]);
        spyc.paste(png(800, 400));
        spyc.says(&["as in [Image #1]: [Image #1]"]);
        spyc.says(&["as in: [Image #1]"]);
        assert_eq!(spyc.previewed(), (800, 400));
    });
}

/// A split the height of the screen has the pane in its left column.
#[test]
fn the_preview_keeps_out_of_a_split_and_goes_with_its_tab() {
    if ran_on_its_own_terminal("the_preview_keeps_out_of_a_split_and_goes_with_its_tab") {
        return;
    }
    with_spyc(ProtocolType::Kitty, (200, 50), |spyc| {
        spyc.paste(png(800, 400));
        spyc.app.state.active_project_mut().vsplit = Some(state::VSplit {
            mode: state::VsplitMode::FullHeight,
            width_pct: 50,
            focus: state::Side::Left,
        });
        spyc.frame();
        spyc.says(&[""]);
        let shown = spyc
            .preview()
            .unwrap_or_else(|| panic!("{}", spyc.screen()));
        assert_eq!(shown.right(), spyc.pane().right());
        assert!(shown.right() < 110, "{shown:?}");
        spyc.app.state.active_project_mut().vsplit = None;
        spyc.frame();
        spyc.app.close_active_tab_now();
        spyc.frame();
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
        assert!(
            spyc.app
                .state
                .active_project()
                .pane
                .pending_images
                .is_empty()
        );
    });
}

/// A program run in spyc's place (`$`, an editor) has the screen cleared after
/// it, so the next frame sends the image, and iTerm2 drops one in a sync wrap.
#[test]
fn iterm2s_image_comes_back_after_a_program_had_the_screen() {
    if ran_on_its_own_terminal("iterm2s_image_comes_back_after_a_program_had_the_screen") {
        return;
    }
    // As spyc does, whose terminal the program takes and gives back.
    crate::terminal::install_signal_handlers();
    for protocol in [ProtocolType::Iterm2, ProtocolType::Kitty] {
        with_spyc(protocol, WIDE, |spyc| {
            spyc.paste(png(800, 400));
            assert!(spyc.preview().is_some(), "{}", spyc.screen());
            spyc.run(vec![Effect::ForegroundExec {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), ":".into()],
                pause_after: false,
                subshell: false,
                cwd: None,
            }]);
            let flash = spyc.app.flash_text().unwrap_or_default().to_owned();
            assert!(!flash.contains("/bin/sh"), "premise: it ran: {flash}");
            let sent = spyc.frame();
            if protocol == ProtocolType::Iterm2 {
                assert_eq!(sent.matches("1337;File").count(), 1);
                assert!(!sent.contains("\x1b[?2026"), "the image was in a sync wrap");
            } else {
                assert!(sent.contains("\x1b_G"), "no image after the program");
            }
            let next = spyc.frame();
            assert!(!next.contains("1337;File"), "sent twice");
        });
    }
}

/// A session in its own jar goes from a terminal to tmux, which takes an image
/// only in its passthrough: one made for the last terminal shows nothing there.
#[test]
fn a_terminal_attached_later_gets_the_image_its_own_way() {
    if ran_on_its_own_terminal("a_terminal_attached_later_gets_the_image_its_own_way") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
        let tmux = "TERM=tmux-256color\nTMUX=/tmp/tmux-1/default,1,0\n";
        crate::terminal::named::attached(Some(crate::terminal::Named::from_text(tmux)));
        spyc.app.runtime.attach.seen += 1;
        spyc.app.view.needs_full_repaint = true;
        let sent = spyc.frame();
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
        assert!(sent.contains("\x1bPtmux;"), "{sent:?}");
    });
}

/// Claude Code started from a shell and quit with its message unsent: the
/// image is above no prompt but the shell's.
#[test]
fn an_agent_that_ended_in_a_shell_tab_takes_the_preview_along() {
    if ran_on_its_own_terminal("an_agent_that_ended_in_a_shell_tab_takes_the_preview_along") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
        spyc.tabs().active_info_mut().command = "zsh".into();
        spyc.frame();
        assert!(spyc.preview().is_none(), "{}", spyc.screen());
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
    });
}

/// What a frame that has to send the image again costs, for the record.
#[test]
fn the_bytes_of_an_image_sent_again() {
    if ran_on_its_own_terminal("the_bytes_of_an_image_sent_again") {
        return;
    }
    for protocol in [
        ProtocolType::Kitty,
        ProtocolType::Iterm2,
        ProtocolType::Sixel,
    ] {
        with_spyc(protocol, (400, 60), |spyc| {
            spyc.paste(png(2000, 1000));
            assert!(spyc.preview().is_some(), "{}", spyc.screen());
            spyc.app.view.needs_full_repaint = true;
            let with = spyc.frame().len();
            println!("{protocol:?}: {with} bytes for a full repaint");
            assert!(with < 2_000_000);
        });
    }
}

/// An agent that asks shows what it would do to the edge of the pane, and the
/// user answers by what is there.
#[test]
fn the_preview_leaves_an_agents_question_whole() {
    if ran_on_its_own_terminal("the_preview_leaves_an_agents_question_whole") {
        return;
    }
    with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
        spyc.paste(png(800, 400));
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
        let command = format!("{}end", "a long command ".repeat(20));
        let asks =
            format!("\x1b[2J\x1b[H{command}\r\nDo you want to proceed?\r\n 1. Yes\r\n 2. No");
        spyc.print(asks.as_bytes());
        spyc.until_pane_shows("2. No");
        spyc.tabs().active_info_mut().activity = crate::pane::tabs::AgentActivity::Blocked;
        spyc.frame();
        assert_eq!(spyc.count(KITTY_CELL), 0, "{}", spyc.screen());
        // One that has its prompt up may have reported that it needs the user.
        spyc.says(&[""]);
        assert!(spyc.preview().is_some(), "{}", spyc.screen());
    });
}
