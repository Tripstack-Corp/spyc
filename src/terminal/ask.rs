//! What spyc asks its terminal, before the first frame and as a terminal
//! attaches, and what it makes of the answers. Everything is asked in one
//! probe (`image_probe`), with one bound on the wait: a terminal that never
//! answers one question holds nothing up for longer (#2254).

use std::io;
use std::sync::atomic::Ordering;

use crossterm::event::{KeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use crossterm::execute;

use super::{KEYBOARD_ENHANCEMENT_SUPPORTED, image_probe, reply_strings};

/// What spyc knows of its terminal before its first frame: with one attached
/// (`probe`), the image protocol it speaks and, for `--color auto` with
/// nothing in the environment to go on (an SSH login: OpenSSH doesn't forward
/// `COLORTERM`), whether it draws 24-bit colour (#2185). Asked before the
/// input reader spawns, as the probe reads the replies from stdin.
pub fn ask_at_start(
    probe: bool,
    cli: crate::config::ColorMode,
) -> (
    Option<ratatui_image::picker::Picker>,
    crate::ui::color_depth::Hints,
) {
    let mut colour = colour_hints();
    if !probe {
        return (None, colour);
    }
    let (picker, truecolor) = ask(colour.asks_terminal(cli));
    colour.answered_24bit = truecolor;
    (picker, colour)
}

/// What the environment says of the terminal's colours.
fn colour_hints() -> crate::ui::color_depth::Hints {
    let set = |var| std::env::var_os(var).is_some();
    let term = std::env::var("TERM").unwrap_or_default();
    crate::ui::color_depth::Hints {
        colorterm: std::env::var("COLORTERM").ok(),
        in_screen: set("STY") && !set("TMUX"),
        multiplexer: set("STY")
            || set("TMUX")
            || term.starts_with("screen")
            || term.starts_with("tmux"),
        answered_24bit: false,
    }
}

/// Ask the terminal that attached: its graphics protocol and font cell size,
/// for inline mermaid rendering, and its keyboard's flag.
pub(super) fn on_attach() -> Option<ratatui_image::picker::Picker> {
    ask(false).0
}

/// Ask the terminal everything spyc asks it, in one probe with one wait: its
/// image protocol, whether it takes the kitty keyboard flag, which is pushed
/// when it does, and, when `truecolor` asks, whether it kept a 24-bit colour.
/// iTerm2 answers none of the Kitty/Sixel queries and so falls back to
/// `Halfblocks` (which renders nothing useful for a diagram). iTerm2 has its
/// own inline-image protocol, so when the env identifies iTerm2 we force it. The protocol is `None` only if
/// the query couldn't be written (→ mermaid `i` reports "no image protocol").
fn ask(truecolor: bool) -> (Option<ratatui_image::picker::Picker>, bool) {
    use ratatui_image::picker::{Picker, ProtocolType};
    let set = |var| std::env::var(var).is_ok_and(|v| !v.is_empty());
    let steer = image_probe::Steer {
        tmux: Picker::halfblocks().tmux_detected(),
        no_kitty_or_sixel: set("WEZTERM_EXECUTABLE") || set("KONSOLE_VERSION"),
        truecolor,
    };
    // The probe writes and reads the terminal itself.
    crate::term_out::drain();
    // SPYC-TRAP(probe-reader-ends-with-probe): read the replies on this thread
    // and stop at the DA1 reply; a reader left on stdin takes the user's keys.
    let Ok(probed) =
        image_probe::probe(io::stdin(), &mut io::stdout(), steer, image_probe::BACKSTOP)
    else {
        push_keyboard_enhancement(false);
        return (None, false);
    };
    push_keyboard_enhancement(probed.keyboard);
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
    // native iTerm2 protocol whenever the env identifies iTerm2 (the detected
    // font size from the successful query is kept).
    let is_iterm = std::env::var("TERM_PROGRAM").is_ok_and(|t| t.contains("iTerm"))
        || std::env::var("LC_TERMINAL").is_ok_and(|t| t.contains("iTerm"));
    if is_iterm && picker.protocol_type() != ProtocolType::Iterm2 {
        picker.set_protocol_type(ProtocolType::Iterm2);
    }
    (Some(picker), probed.truecolor)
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
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        );
    }
}
