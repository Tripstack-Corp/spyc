//! What spyc asks its terminal, before the first frame and as a terminal
//! attaches, and what it makes of the answers. Everything is asked in one
//! probe (`image_probe`), with one bound on the wait: a terminal that never
//! answers one question holds nothing up for longer (#2254).
//!
//! At a start spyc writes the questions itself, as it has nothing else to do.
//! To a terminal that attaches they go through the writer (`term_out`), so
//! one that stops reading holds the loop for the probe's wait at most (#2212).
//! That wait running out says nothing of the terminal: [`Look::Unanswered`],
//! and the loop looks again once the terminal reads (`app::proc`).

use std::io::{self, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::{Event, KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use crossterm::execute;

use super::{KEYBOARD_ENHANCEMENT_SUPPORTED, image_probe, named, reply_strings};

/// What a look at the terminal found, and whether it was one.
pub struct Known {
    /// The image protocol it speaks. `None` only if the questions couldn't
    /// be written (→ mermaid `i` reports "no image protocol").
    pub picker: Option<ratatui_image::picker::Picker>,
    pub colours: crate::ui::color_depth::Hints,
    /// What was typed before it had answered.
    pub typed: Vec<Event>,
    pub look: Look,
}

/// Whether the terminal has been looked at.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    #[default]
    Made,
    /// The probe's wait ran out first: it doesn't read, or is slow. `taken`:
    /// the writer had written the questions by then.
    Unanswered { taken: bool },
}

/// What spyc knows of its terminal before its first frame: with one attached
/// (`probe`), the image protocol it speaks and, for `--color auto` with
/// nothing in what names it to go on (an SSH login: OpenSSH doesn't forward
/// `COLORTERM`), whether it draws 24-bit colour (#2185, #2234). Asked with no
/// input reader running, as the probe reads the replies from stdin. Last, what
/// was typed before the terminal had answered.
pub fn ask_at_start(
    probe: bool,
    cli: crate::config::ColorMode,
) -> (
    Option<ratatui_image::picker::Picker>,
    crate::ui::color_depth::Hints,
    Vec<Event>,
) {
    if !probe {
        return (None, named::now().colours(), Vec::new());
    }
    // The probe writes to the terminal itself.
    crate::term_out::drain();
    let known = ask(cli, false, &mut io::stdout());
    (known.picker, known.colours, known.typed)
}

/// [`ask_at_start`] of a terminal that attached, the input reader parked:
/// never longer than the probe's wait. `again`: it was asked before, and
/// hadn't answered in time; unanswered again, only `typed` and `look` count.
pub fn ask_attached(cli: crate::config::ColorMode, again: bool) -> Known {
    let mut known = ask(cli, again, &mut ThroughWriter::default());
    if let Look::Unanswered { taken } = &mut known.look {
        *taken = crate::term_out::drained_within(Duration::ZERO);
    }
    known
}

/// The terminal, written to through the writer.
#[derive(Default)]
struct ThroughWriter(crate::term_out::TermOut);

impl Write for ThroughWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl AsFd for ThroughWriter {
    fn as_fd(&self) -> BorrowedFd<'_> {
        rustix::stdio::stdout()
    }
}

/// Ask the terminal, on `out`, everything spyc asks it, in one probe with one
/// wait: its image protocol, whether it takes the kitty keyboard flag, which is
/// pushed when it does, and, when nothing else tells, whether it kept a 24-bit
/// colour. iTerm2 answers none of the Kitty/Sixel queries and so falls back to
/// `Halfblocks` (which renders nothing useful for a diagram). iTerm2 has its
/// own inline-image protocol, so when the terminal's name (`named`) is
/// iTerm2's we force it.
fn ask(cli: crate::config::ColorMode, again: bool, out: &mut (impl Write + AsFd)) -> Known {
    use ratatui_image::picker::ProtocolType;
    named::have_tmux_pass_on();
    let terminal = named::now();
    let mut colours = terminal.colours();
    let steer = image_probe::Steer {
        tmux: terminal.images_in_tmux(),
        no_kitty_or_sixel: terminal.no_kitty_or_sixel(),
        otherwise: terminal.image_protocol(),
        truecolor: colours.asks_terminal(cli),
        again,
    };
    // SPYC-TRAP(probe-reader-ends-with-probe): read the replies on this thread
    // and stop at the DA1 reply; a reader left on stdin takes the user's keys.
    let Ok(probed) = image_probe::probe(io::stdin(), out, steer, image_probe::BACKSTOP) else {
        named::answered_24bit(false);
        push_keyboard_enhancement(false);
        return Known {
            picker: None,
            colours,
            typed: Vec::new(),
            look: Look::Made,
        };
    };
    let unanswered = probed.unanswered();
    // Unanswered again, it takes back nothing found before.
    if !(again && unanswered) {
        named::answered_24bit(probed.truecolor);
    }
    colours.answered_24bit = probed.truecolor;
    // Pushed after the first look, it is still on the terminal's stack.
    if !(again && super::keyboard_enhancement_supported()) {
        push_keyboard_enhancement(probed.keyboard);
    }
    let look = if unanswered {
        Look::Unanswered { taken: true }
    } else {
        Look::Made
    };
    // Answers it stopped before may still come, to the input reader (#2208).
    reply_strings::post_owed(probed.owed);
    let mut picker = probed.picker;
    // SPYC-TRAP(iterm-osc1337): do not drop the iTerm2 override below — iTerm2
    // answers the Kitty probe but only its native OSC 1337 actually paints, so
    // images silently fail to render on iTerm2 without it.
    // iTerm2 (3.5+) also implements the Kitty graphics protocol, so the probe
    // detects Kitty — but iTerm2's Kitty emulation doesn't paint reliably here,
    // while its native inline-image protocol (OSC 1337) does. And without a
    // graphics response it falls back to Halfblocks. Either way, prefer the
    // native iTerm2 protocol whenever the terminal's name is iTerm2's (the
    // detected font size from the successful query is kept).
    if terminal.is_iterm2() && picker.protocol_type() != ProtocolType::Iterm2 {
        picker.set_protocol_type(ProtocolType::Iterm2);
    }
    Known {
        picker: Some(picker),
        colours,
        typed: probed.typed,
        look,
    }
}

/// Push the kitty keyboard flag when the terminal takes it (`supported`).
///
/// It has the terminal send unambiguous modifier info on every key. The big
/// practical win is Option+Enter on macOS: without it, terminals like Ghostty,
/// Kitty, WezTerm, foot, and modern iTerm2 either fold it into Alt+Enter or
/// send it as ESC+Enter ambiguously. With `DISAMBIGUATE_ESCAPE_CODES` it is an
/// unambiguous Alt+Enter `KeyEvent` every time, and `pane::input::encode_key`
/// folds it to a `\n` newline (multi-line input in Claude).
///
/// The answer is cached in `KEYBOARD_ENHANCEMENT_SUPPORTED` so `resume_tui`
/// can push it again after a `$EDITOR`/`;`/`$` handoff without asking on
/// every return.
fn push_keyboard_enhancement(supported: bool) {
    KEYBOARD_ENHANCEMENT_SUPPORTED.store(supported, Ordering::Relaxed);
    if supported {
        let _ = execute!(
            crate::term_out::TermOut::default(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
}
