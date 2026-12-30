//! What of a preview's image reaches the terminal, and when: its data once
//! where the terminal keeps it, and never for a frame that leaves its place
//! alone.

use super::*;
use crate::terminal::{Named, named};

/// The terminal says who it is by its variables, as `spyc attach` writes them.
pub(super) fn terminal_is(vars: &str) {
    named::attached(Some(Named::from_text(vars)));
}

pub(super) const KITTY: &str = "TERM=xterm-kitty\n";
const GHOSTTY: &str = "TERM=xterm-256color\nTERM_PROGRAM=ghostty\n";
pub(super) const OTHER: &str = "TERM=xterm-256color\n";
const TMUX: &str = "TERM=tmux-256color\nTMUX=/tmp/tmux-1/default,1,0\n";

/// The data of how many images is in `sent`.
fn images(sent: &str) -> usize {
    ["a=T,", "1337;File", "\x1bP"]
        .map(|start| sent.matches(start).count())
        .iter()
        .sum()
}

/// The ids of Kitty's images that `sent` has the data of, or deletes.
fn ids(sent: &str, before: &str, after: &str) -> Vec<u32> {
    let found = regex::Regex::new(&format!("{before}i=([0-9]+){after}")).unwrap();
    let id = |c: regex::Captures<'_>| c[1].parse().unwrap();
    found.captures_iter(sent).map(id).collect()
}

pub(super) fn data_of(sent: &str) -> Vec<u32> {
    ids(sent, "", ",a=T,")
}

pub(super) fn deleted(sent: &str) -> Vec<u32> {
    ids(sent, "a=d,d=I,", "")
}

impl Spyc {
    /// What the terminal was sent since the last time this was asked.
    pub(super) fn sent(&mut self) -> String {
        std::mem::take(&mut self.sent)
    }

    /// The keys that go on after `^a`, shown and gone again.
    pub(super) fn popup_opens_and_closes(&mut self) {
        self.press(KeyCode::Char('a'), KeyModifiers::CONTROL);
        let due = self.ctx.last_refresh;
        self.app.view.chord_hint_due = Some(due);
        self.app.settle_chord_hint(due, &mut self.ctx);
        assert!(self.app.view.chord_hint.is_some(), "premise: a popup");
        self.frame();
        self.press(KeyCode::Esc, KeyModifiers::NONE);
        self.frame();
        assert!(self.app.view.chord_hint.is_none(), "premise: it closed");
    }

    /// `^L` in the file list, which the pane's program doesn't get.
    fn redraw_key(&mut self) {
        self.app.state.active_project_mut().focus = state::Focus::FileList;
        self.press(KeyCode::Char('l'), KeyModifiers::CONTROL);
        self.app.state.active_project_mut().focus = state::Focus::Pane;
        self.frame();
    }

    fn prompt_grows(&mut self) {
        let mut prompt = vec!["a"];
        for _ in 0..5 {
            prompt.push("b");
            self.says(&prompt);
        }
        self.says(&[""]);
    }

    /// Another terminal attached to spyc's own jar.
    fn attached_from(&mut self, vars: &str) {
        terminal_is(vars);
        self.app.runtime.attach.seen += 1;
        self.app.view.needs_full_repaint = true;
        self.frame();
    }
}

/// One thing a user does.
type Step = (&'static str, fn(&mut Spyc));

const WORK: [Step; 7] = [
    ("a paste", |s| s.paste(png(2000, 1000))),
    ("ten keys", |s| {
        for c in "abcdefghij".chars() {
            s.press(KeyCode::Char(c), KeyModifiers::NONE);
            s.until_pane_shows(&c.to_string());
            s.frame();
        }
    }),
    ("the prompt grows five times", Spyc::prompt_grows),
    ("a popup opened and closed", Spyc::popup_opens_and_closes),
    ("^L", Spyc::redraw_key),
    ("a tab switched away and back", |s| {
        s.chord('2');
        s.frame();
        s.chord('1');
        s.frame();
    }),
    ("a client attached", |s| s.attached_from(KITTY)),
];

/// The bytes of a user's work with an image pasted, for the record, and how
/// often its data is among them.
#[test]
fn the_bytes_of_working_with_a_preview() {
    if ran_on_its_own_terminal("sent::the_bytes_of_working_with_a_preview") {
        return;
    }
    let mut often = Vec::new();
    for size in [WIDE, (400, 60)] {
        for protocol in [
            ProtocolType::Kitty,
            ProtocolType::Iterm2,
            ProtocolType::Sixel,
        ] {
            with_spyc(protocol, size, |spyc| {
                terminal_is(KITTY);
                let cwd = spyc.app.state.active_project().left.listing.dir.clone();
                spyc.open_tab(&cwd, "claude");
                spyc.frame();
                spyc.says(&[""]);
                spyc.chord('1');
                spyc.frame();
                spyc.sent();
                let mut images_in = Vec::new();
                for (what, work) in WORK {
                    work(spyc);
                    let sent = spyc.sent();
                    println!(
                        "BYTES {}x{} {protocol:?} | {what} | {} | {}",
                        size.0,
                        size.1,
                        sent.len(),
                        images(&sent)
                    );
                    images_in.push(images(&sent));
                    assert!(spyc.preview().is_some(), "{what}:\n{}", spyc.screen());
                }
                often.push((protocol, images_in));
            });
        }
    }
    for (protocol, images_in) in often {
        if protocol == ProtocolType::Kitty {
            // Its data goes with the paste, with ^L for a terminal that was
            // reset, and to a terminal that never had it.
            assert_eq!(images_in, [1, 0, 0, 0, 1, 0, 1]);
        } else {
            assert_eq!(images_in[..2], [1, 0], "{protocol:?}");
        }
    }
}

/// Kitty and Ghostty keep an image that is placed for placeholder cells when
/// the screen is cleared: the cells alone go again.
#[test]
fn a_cleared_screen_gets_kittys_cells_again_and_not_its_data() {
    if ran_on_its_own_terminal("sent::a_cleared_screen_gets_kittys_cells_again_and_not_its_data") {
        return;
    }
    for vars in [KITTY, GHOSTTY] {
        with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
            terminal_is(vars);
            spyc.paste(png(800, 400));
            assert_eq!(data_of(&spyc.sent()).len(), 1);
            let cells = spyc.count(KITTY_CELL);
            assert!(cells > 0, "{}", spyc.screen());
            let works: [Step; 3] = [
                ("a full repaint", |s| {
                    s.app.view.needs_full_repaint = true;
                    s.frame();
                }),
                ("a popup", Spyc::popup_opens_and_closes),
                ("a resize that leaves the box as it was", |s| {
                    // As `App::handle_resize` asks.
                    s.app.view.needs_full_repaint = true;
                    s.resize((121, 40));
                }),
            ];
            for (what, work) in works {
                work(spyc);
                let sent = spyc.sent();
                assert!(sent.contains("\x1b[2J"), "premise: {what} clears");
                assert!(!sent.contains("\x1b_G"), "{what} sent an image command");
                assert_eq!(spyc.count(KITTY_CELL), cells, "{what}:\n{}", spyc.screen());
            }
        });
    }
}

/// A terminal that may have lost the image is sent its data again: one that
/// isn't known to keep it, tmux with whatever is outside it, any once the user
/// asks with `^L`, and one that another program had.
#[test]
fn a_terminal_that_may_have_lost_the_image_gets_its_data_again() {
    if ran_on_its_own_terminal("sent::a_terminal_that_may_have_lost_the_image_gets_its_data_again")
    {
        return;
    }
    crate::terminal::install_signal_handlers();
    let clears: Step = ("a clear", |s| {
        s.app.view.needs_full_repaint = true;
        s.frame();
    });
    let asks: Step = ("^L", Spyc::redraw_key);
    let program: Step = ("a program", |s| {
        s.run(vec![Effect::ForegroundExec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), ":".into()],
            pause_after: false,
            subshell: false,
            cwd: None,
        }]);
        s.frame();
    });
    for (vars, (what, work)) in [
        (OTHER, clears),
        (TMUX, clears),
        (TMUX, asks),
        (KITTY, asks),
        (KITTY, program),
    ] {
        with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
            terminal_is(vars);
            spyc.paste(png(800, 400));
            let first = data_of(&spyc.sent());
            assert_eq!(first.len(), 1);
            work(spyc);
            assert_eq!(data_of(&spyc.sent()), first, "{what} in {vars}");
            assert!(spyc.count(KITTY_CELL) > 0, "{}", spyc.screen());
        });
    }
}

/// The terminal keeps an image till it is told to let it go: as soon as its
/// preview goes for good, and not while it is only out of sight.
#[test]
fn an_image_whose_preview_is_gone_for_good_is_deleted_once() {
    if ran_on_its_own_terminal("sent::an_image_whose_preview_is_gone_for_good_is_deleted_once") {
        return;
    }
    let sends: Step = ("its message sent", |s| {
        s.press(KeyCode::Enter, KeyModifiers::NONE);
    });
    let closes: Step = ("its tab closed", |s| s.app.close_active_tab_now());
    let newer: Step = ("a newer one", |s| {
        let asked = s.press_paste();
        s.land(asked, png(300, 600));
    });
    for (vars, (what, ends)) in [
        (KITTY, sends),
        (KITTY, closes),
        (KITTY, newer),
        (TMUX, sends),
    ] {
        with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
            terminal_is(vars);
            let cwd = spyc.app.state.active_project().left.listing.dir.clone();
            spyc.open_tab(&cwd, "claude");
            spyc.frame();
            spyc.says(&[""]);
            spyc.chord('1');
            spyc.paste(png(800, 400));
            let id = data_of(&spyc.sent());
            assert_eq!(id.len(), 1);
            spyc.chord('2');
            spyc.frame();
            spyc.chord('1');
            spyc.popup_opens_and_closes();
            assert_eq!(deleted(&spyc.sent()), [0; 0], "only out of sight");
            ends(spyc);
            spyc.frame();
            let sent = spyc.sent();
            assert_eq!(deleted(&sent), id, "{what}");
            let wrapped = sent.contains("\x1bPtmux;\x1b\x1b_Ga=d,");
            assert_eq!(wrapped, vars == TMUX, "{what}");
            spyc.frame();
            assert_eq!(deleted(&spyc.sent()), [0; 0], "{what}: twice");
        });
    }
}

/// A program that takes the screen, and the shell after spyc, get a terminal
/// that holds none of spyc's images. Each screen has its own, so it is told
/// before spyc leaves the alternate one.
#[test]
fn the_terminal_is_given_away_without_the_image() {
    if ran_on_its_own_terminal("sent::the_terminal_is_given_away_without_the_image") {
        return;
    }
    let ways: [Step; 3] = [
        ("a program", |s| {
            crate::suspend_tui(&mut s.terminal).unwrap();
        }),
        ("the end", |s| {
            crate::terminal::restore_terminal(&mut s.terminal).unwrap();
        }),
        ("^d in its own jar", |s| {
            crate::terminal::detach_reset(&mut s.terminal).unwrap();
        }),
    ];
    for (what, gives) in ways {
        with_spyc(ProtocolType::Kitty, WIDE, |spyc| {
            terminal_is(KITTY);
            spyc.paste(png(800, 400));
            let id = data_of(&spyc.sent());
            let handed = handed_over(|| gives(spyc)).concat();
            let handed = String::from_utf8(handed).unwrap();
            assert_eq!(deleted(&handed), id, "{what}: {handed:?}");
            let at = |what: &str| handed.find(what).unwrap_or(usize::MAX);
            assert!(at("a=d,") < at("\x1b[2J").min(at("\x1b[?1049l")), "{what}");
        });
    }
}

/// iTerm2 and Sixel have the image in the cells it is over, and are sent it
/// for no frame that leaves those cells alone.
#[test]
fn work_beside_the_image_sends_it_to_no_terminal() {
    if ran_on_its_own_terminal("sent::work_beside_the_image_sends_it_to_no_terminal") {
        return;
    }
    for protocol in [
        ProtocolType::Kitty,
        ProtocolType::Iterm2,
        ProtocolType::Sixel,
    ] {
        with_spyc(protocol, WIDE, |spyc| {
            terminal_is(OTHER);
            spyc.paste(png(800, 400));
            assert_eq!(images(&spyc.sent()), 1);
            let works: [Step; 5] = [
                // Its rows go by under the image, wide characters too.
                ("the agent writes", |s| {
                    for n in 0..5 {
                        let wide = "\u{754c}".repeat(usize::from(s.pane().width) / 2);
                        let line = format!("\x1b7\x1b[{};1H{wide}\x1b8", n + 2);
                        s.print(line.as_bytes());
                        s.says(&[""]);
                    }
                }),
                ("a flash", |s| s.app.state.flash_info("said")),
                ("the list's cursor", |s| {
                    s.app.state.active_project_mut().focus = state::Focus::FileList;
                    s.press(KeyCode::Char('j'), KeyModifiers::NONE);
                }),
                ("the focus", |s| {
                    s.app.state.active_project_mut().focus = state::Focus::Pane;
                }),
                ("the message", |s| {
                    s.says(&["look"]);
                }),
            ];
            for (what, work) in works {
                work(spyc);
                spyc.frame();
                let sent = spyc.sent();
                assert_eq!(images(&sent), 0, "{protocol:?}, {what}");
                assert!(!sent.contains("\x1b_G"), "{protocol:?}, {what}");
                assert!(spyc.preview().is_some(), "{what}:\n{}", spyc.screen());
            }
        });
    }
}

/// The pixels of the image in `sent`: Kitty's and iTerm2's escapes say how
/// many, Sixel's are counted.
fn pixels(sent: &str) -> (u32, u32) {
    for said in [
        "s=([0-9]+),v=([0-9]+),",
        "width=([0-9]+)px;height=([0-9]+)px;",
    ] {
        if let Some(c) = regex::Regex::new(said).unwrap().captures(sent) {
            return (c[1].parse().unwrap(), c[2].parse().unwrap());
        }
    }
    let sixel = sent.split_once("\x1bP").expect("an image was sent").1;
    let sixel = sixel.split_once('q').unwrap().1;
    sixel_pixels(sixel.split_once("\x1b\\").unwrap().0)
}

/// Each character paints a column six pixels high, `!` and a number so many of
/// them; `$` goes back to the row's start, `-` to the next, and `#` and its
/// numbers are a colour.
fn sixel_pixels(sixel: &str) -> (u32, u32) {
    let (mut wide, mut tall, mut x, mut y) = (0, 0, 0, 0);
    let mut rest = sixel;
    while let Some(c) = rest.chars().next() {
        rest = &rest[1..];
        let numbers = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        let mut many = 1;
        let mut painted = c;
        if c == '!' {
            many = rest[..rest.len() - numbers.len()].parse().unwrap();
            painted = numbers.chars().next().unwrap();
            rest = &numbers[1..];
        } else if c == '#' {
            rest = numbers;
        }
        match painted {
            '$' => x = 0,
            '-' => (x, y) = (0, y + 6),
            '?'..='~' => {
                x += many;
                let bits = painted as u32 - 63;
                if bits != 0 {
                    wide = wide.max(x);
                    tall = tall.max(y + 32 - bits.leading_zeros());
                }
            }
            _ => {}
        }
    }
    (wide, tall)
}

/// However large the image, no more of it goes than its box shows.
#[test]
fn no_more_pixels_are_sent_than_the_box_shows() {
    if ran_on_its_own_terminal("sent::no_more_pixels_are_sent_than_the_box_shows") {
        return;
    }
    for protocol in [
        ProtocolType::Kitty,
        ProtocolType::Iterm2,
        ProtocolType::Sixel,
    ] {
        for size in [WIDE, (400, 60)] {
            for (w, h) in [(3000, 2000), (3000, 40), (40, 3000), (30, 30), (777, 333)] {
                with_spyc(protocol, size, |spyc| {
                    spyc.paste(png(w, h));
                    let sent = spyc.sent();
                    let shown = spyc.preview().expect("a preview");
                    let (wide, tall) = pixels(&sent);
                    println!("{protocol:?} {w}x{h}: {wide}x{tall} in {shown:?}");
                    // The test's cells are 10 by 20 pixels, and the box has a border.
                    assert!(wide <= u32::from(shown.width - 2) * 10, "{wide}");
                    assert!(tall <= u32::from(shown.height - 2) * 20, "{tall}");
                });
            }
        }
    }
}
