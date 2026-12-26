//! Truecolor → 256-colour auto-degrade.
//!
//! spyc's theme (and syntect highlighting, diffs, the spice gradient, and ANSI
//! passthrough in the pager) emit 24-bit `Color::Rgb`, which crossterm writes as
//! `\x1b[38;2;r;g;bm`. Terminals that can't parse that SGR — notably macOS's
//! bundled GNU screen 4.00.03 (Oct 2006), frozen at pre-GPLv3 and truecolor-blind
//! — drop the whole attribute, so every colour, background, and highlight vanishes.
//!
//! The fix is a single choke point: after the pure render pass fills the frame
//! buffer, [`downgrade_buffer`] rewrites every `Rgb` cell to the nearest xterm
//! 256-colour index when the resolved [`ColorDepth`] isn't `TrueColor`. Because it
//! runs on the finished buffer it catches *all* colour sources, not just the theme.
//! `TrueColor` is a no-op, so capable terminals pay nothing.
//!
//! `$NO_COLOR` is settled here too ([`Hints::colours`], [`strip_buffer`]), and
//! crossterm's own reading of it is turned off (`terminal::setup_terminal`): it
//! knows nothing of `--color`, and writes a colour it leaves out as an empty
//! SGR, a reset that undoes the bold or reverse video set just before it.

use std::cmp::Reverse;
use std::collections::HashMap;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::config::ColorMode;

/// The concrete colour depth spyc renders at — resolved at startup, and for each
/// terminal that attaches to its own jar, from the
/// [`ColorMode`] preference (CLI > config > auto: `$COLORTERM`, else the
/// terminal's own answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorDepth {
    /// 24-bit RGB — emit `Color::Rgb` unchanged (the native path).
    TrueColor,
    /// xterm 256-colour — quantize every `Color::Rgb` to a `Color::Indexed`.
    Ansi256,
}

/// Resolve the effective depth. Precedence: an explicit `cli` (`--color`) wins,
/// else the config `[layout] color_depth`, else — for `Auto`:
///
/// - **inside GNU screen** (`in_screen`) → 256, *ignoring* `$COLORTERM`. Screen
///   inherits `COLORTERM=truecolor` from the outer terminal but does not itself
///   render 24-bit SGR (the ancient macOS 4.00.03 can't; 5.x needs `truecolor on`
///   and is off by default), so the claim is a lie. Its 256-colour support is
///   solid, so 256 is the reliable default. Explicit `--color truecolor` still
///   forces it for a screen configured to pass RGB through.
/// - otherwise → truecolor when `$COLORTERM` advertises `truecolor`/`24bit` (the
///   de-facto `COLORTERM` convention), or when the terminal, asked, said it
///   draws 24-bit colour (`answered_24bit`, [`Hints::asks_terminal`]); else 256. No
///   answer is never a yes.
pub fn resolve(
    cli: ColorMode,
    config: ColorMode,
    colorterm: Option<&str>,
    in_screen: bool,
    answered_24bit: bool,
) -> ColorDepth {
    let mode = if cli == ColorMode::Auto { config } else { cli };
    match mode {
        ColorMode::TrueColor => ColorDepth::TrueColor,
        ColorMode::Ansi256 => ColorDepth::Ansi256,
        ColorMode::Auto => {
            let truecolor = !in_screen && (claims_24bit(colorterm) || answered_24bit);
            if truecolor {
                ColorDepth::TrueColor
            } else {
                ColorDepth::Ansi256
            }
        }
    }
}

/// Whether `$COLORTERM` advertises 24-bit colour.
fn claims_24bit(colorterm: Option<&str>) -> bool {
    colorterm.is_some_and(|c| c.contains("truecolor") || c.contains("24bit"))
}

/// What spyc knows of its terminal's colours: what the variables that name it
/// say (`terminal::named`), and what it answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints {
    /// `$COLORTERM`.
    pub colorterm: Option<String>,
    /// Inside GNU screen: `$STY` set, not tmux.
    pub in_screen: bool,
    /// Under a multiplexer, here or at the other end of an SSH login: `$STY`
    /// or `$TMUX` set, or a `TERM` of `screen…` or `tmux…`.
    pub multiplexer: bool,
    /// The terminal, asked, said it draws 24-bit colour (#2185).
    pub answered_24bit: bool,
    /// `$NO_COLOR` set, and not empty (#2601).
    pub no_color: bool,
}

/// How spyc colours a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colours {
    /// The depth its colours are drawn at.
    pub depth: ColorDepth,
    /// Whether it starts with none, in mono: `$NO_COLOR` says so and nobody
    /// named a depth. `C` turns them on, at `depth`.
    pub none: bool,
}

impl Hints {
    /// How to colour the terminal these hints are of. A depth named by
    /// `--color`, or by the config, wins over `$NO_COLOR`; `auto` names none.
    pub fn colours(&self, cli: ColorMode, config: ColorMode) -> Colours {
        Colours {
            depth: self.resolve(cli, config),
            none: self.no_color && cli == ColorMode::Auto && config == ColorMode::Auto,
        }
    }

    /// Whether to ask the terminal if it draws 24-bit colour (#2185):
    /// `--color auto` (the config isn't read yet; one that forces a depth
    /// ignores the answer) with no `$COLORTERM` claim, which OpenSSH doesn't
    /// forward, and no multiplexer. A multiplexer draws for its clients itself:
    /// tmux's passthrough would carry the question to the terminal outside it,
    /// whose answer says nothing of tmux, and GNU screen passes a DCS's text
    /// to its terminal as it stands.
    pub fn asks_terminal(&self, cli: ColorMode) -> bool {
        cli == ColorMode::Auto && !claims_24bit(self.colorterm.as_deref()) && !self.multiplexer
    }

    /// [`resolve`] with these hints.
    pub fn resolve(&self, cli: ColorMode, config: ColorMode) -> ColorDepth {
        resolve(
            cli,
            config,
            self.colorterm.as_deref(),
            self.in_screen,
            self.answered_24bit,
        )
    }
}

/// What the spyc a `^d` or `:detach project` starts in a session's own jar is
/// told of the depth this one draws in. It starts with no terminal to ask,
/// so a session drawn in truecolor hands on `COLORTERM=truecolor` (#2185),
/// which [`resolve`] reads as the user's own claim: a config or `--color`
/// there still wins. It stands until a terminal attaches and says what it is
/// (`terminal::named`).
pub fn handed_on_env(depth: ColorDepth) -> Vec<(&'static str, &'static str)> {
    match depth {
        ColorDepth::TrueColor => vec![("COLORTERM", "truecolor")],
        ColorDepth::Ansi256 => Vec::new(),
    }
}

/// Rewrite every truecolor cell in `buf` to the resolved depth in place.
/// No-op for `TrueColor`. Runs once per frame on the whole finished buffer,
/// after the pure `&self` render pass and before the diff.
pub fn downgrade_buffer(buf: &mut Buffer, depth: ColorDepth) {
    if depth == ColorDepth::TrueColor {
        return;
    }
    for cell in &mut buf.content {
        cell.fg = downgrade(cell.fg, depth);
        cell.bg = downgrade(cell.bg, depth);
        cell.underline_color = downgrade(cell.underline_color, depth);
    }
}

/// Draw every cell of `buf` in the terminal's own colours, its attributes
/// kept: a frame under `$NO_COLOR`. A background becomes reverse video, since
/// the cursor's row, a selection and a chip are marked with nothing else, in
/// mono too. A cell reversed on a background is a mark on a mark, such as the
/// edit cursor on a selected row: it is drawn plain, which sets it apart from
/// that row, and underlined, which sets it apart from a plain one. On the
/// finished buffer, as [`downgrade_buffer`] is, so it holds for what a program
/// in a pane draws and for highlighted code as for the theme.
pub fn strip_buffer(buf: &mut Buffer) {
    for cell in &mut buf.content {
        cell.fg = Color::Reset;
        if cell.bg != Color::Reset {
            cell.bg = Color::Reset;
            if cell.modifier.contains(Modifier::REVERSED) {
                cell.modifier.remove(Modifier::REVERSED);
                cell.modifier.insert(Modifier::UNDERLINED);
            } else {
                cell.modifier.insert(Modifier::REVERSED);
            }
        }
        cell.underline_color = Color::Reset;
    }
}

/// Before [`strip_buffer`], tell a pane program's marks from the background it
/// paints its screen with: in `area`, the commonest background and none at all
/// change places, so the screen is drawn plain and what differs from it is
/// reversed. Only where the program paints its screen: where a quarter of the
/// cells or more have no background, a background is itself the mark.
pub fn part_ground(buf: &mut Buffer, area: Rect) {
    let area = area.intersection(buf.area);
    let mut counts: HashMap<Color, (usize, Reverse<usize>)> = HashMap::new();
    let mut bare = 0;
    for (at, position) in area.positions().enumerate() {
        match buf[position].bg {
            Color::Reset => bare += 1,
            bg => counts.entry(bg).or_insert((0, Reverse(at))).0 += 1,
        }
    }
    if bare * 4 >= area.area() as usize {
        return;
    }
    // Of two as common, the first drawn: an arbitrary one could change from
    // frame to frame.
    let Some((&ground, _)) = counts.iter().max_by_key(|(_, rank)| **rank) else {
        return;
    };
    for position in area.positions() {
        let cell = &mut buf[position];
        if cell.bg == ground {
            cell.bg = Color::Reset;
        } else if cell.bg == Color::Reset {
            cell.bg = ground;
        }
    }
}

/// Map one colour to the target depth. Only `Rgb` is touched; named / indexed
/// colours already render everywhere and pass through untouched.
pub fn downgrade(color: Color, depth: ColorDepth) -> Color {
    match (depth, color) {
        (ColorDepth::Ansi256, Color::Rgb(r, g, b)) => Color::Indexed(rgb_to_ansi256(r, g, b)),
        _ => color,
    }
}

/// The six component levels of the xterm 6×6×6 colour cube (indices 16..=231).
const CUBE_STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Nearest xterm 256-colour index for an RGB triple. Considers both the 6×6×6
/// colour cube and the 24-step greyscale ramp (232..=255) and picks whichever is
/// closer by squared Euclidean distance — so neutral greys land on the grey ramp
/// (finer than the cube) and saturated colours land in the cube.
pub fn rgb_to_ansi256(r: u8, g: u8, b: u8) -> u8 {
    // Colour-cube candidate: snap each channel to its nearest cube level.
    let ri = nearest_cube_level(r);
    let gi = nearest_cube_level(g);
    let bi = nearest_cube_level(b);
    let cube_idx = 16 + 36 * ri + 6 * gi + bi;
    let cube_rgb = (CUBE_STEPS[ri], CUBE_STEPS[gi], CUBE_STEPS[bi]);

    // Greyscale-ramp candidate: value 8 + 10*n for n in 0..=23 (232..=255).
    let avg = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let n = (avg.saturating_sub(8) + 5) / 10; // round to nearest ramp step
    let n = n.min(23);
    let gray_val = (8 + 10 * n) as u8;
    let gray_idx = 232 + n as usize;

    if dist2((r, g, b), cube_rgb) <= dist2((r, g, b), (gray_val, gray_val, gray_val)) {
        cube_idx as u8
    } else {
        gray_idx as u8
    }
}

/// Index (0..=5) of the cube level nearest to `v`, the lower of two as near.
const fn nearest_cube_level(v: u8) -> usize {
    NEAREST_LEVEL[v as usize] as usize
}

/// [`nearest_cube_level`] of every component: a frame asks it three times for
/// each truecolor cell.
const NEAREST_LEVEL: [u8; 256] = {
    let mut nearest = [0; 256];
    let mut level = 0;
    let mut v = 0;
    while v < nearest.len() {
        while level + 1 < CUBE_STEPS.len()
            && CUBE_STEPS[level + 1].abs_diff(v as u8) < CUBE_STEPS[level].abs_diff(v as u8)
        {
            level += 1;
        }
        nearest[v] = level as u8;
        v += 1;
    }
    nearest
};

/// Squared Euclidean distance between two RGB triples.
fn dist2(a: (u8, u8, u8), b: (u8, u8, u8)) -> i32 {
    let dr = i32::from(a.0) - i32::from(b.0);
    let dg = i32::from(a.1) - i32::from(b.1);
    let db = i32::from(a.2) - i32::from(b.2);
    dr * dr + dg * dg + db * db
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2601: `$NO_COLOR` holds until a depth is named, by either; the depth
    /// `C` turns colours on at is worked out all the same.
    #[test]
    fn no_color_gives_way_to_a_named_depth() {
        use ColorMode::{Ansi256, Auto, TrueColor};
        let hints = Hints {
            colorterm: Some("truecolor".into()),
            no_color: true,
            ..Hints::default()
        };
        for (cli, config, depth, none) in [
            (Auto, Auto, ColorDepth::TrueColor, true),
            (Ansi256, Auto, ColorDepth::Ansi256, false),
            (Auto, TrueColor, ColorDepth::TrueColor, false),
        ] {
            let want = Colours { depth, none };
            assert_eq!(hints.colours(cli, config), want, "{cli:?} {config:?}");
        }
        let unset = Hints::default().colours(Auto, Auto);
        assert!(!unset.none, "nothing asked for no colour");
    }

    /// A frame with no colour keeps none, an underline's own included, and a
    /// mark over a background shows on either side of the row.
    #[test]
    fn a_stripped_cell_keeps_its_marks_and_no_colour() {
        const NONE: Modifier = Modifier::empty();
        const REVERSED: Modifier = Modifier::REVERSED;
        const UNDERLINED: Modifier = Modifier::UNDERLINED;
        for (bg, modifier, want) in [
            (Color::Reset, NONE, NONE),
            (Color::Blue, NONE, REVERSED),
            (Color::Reset, REVERSED, REVERSED),
            (Color::Blue, REVERSED, UNDERLINED),
            (Color::Blue, UNDERLINED, REVERSED.union(UNDERLINED)),
        ] {
            let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
            let cell = &mut buf.content[0];
            (cell.fg, cell.bg, cell.modifier) = (Color::Red, bg, modifier);
            cell.underline_color = Color::Green;
            strip_buffer(&mut buf);
            let cell = &buf.content[0];
            assert_eq!(cell.modifier, want, "{bg:?} {modifier:?}");
            let colours = [cell.fg, cell.bg, cell.underline_color];
            assert_eq!(colours, [Color::Reset; 3], "{bg:?} {modifier:?}");
        }
    }

    /// A painted screen's own background changes places with none; where a
    /// quarter of the cells have none, a background is left as the mark it is.
    /// Cells outside the area aren't the program's.
    #[test]
    fn a_painted_screens_background_is_no_mark() {
        const PLAIN: Color = Color::Reset;
        const BLUE: Color = Color::Blue;
        const CYAN: Color = Color::Cyan;
        let parted = |cells: [Color; 8]| {
            let mut buf = Buffer::empty(Rect::new(0, 0, 9, 1));
            for (cell, bg) in buf.content.iter_mut().zip(cells) {
                cell.bg = bg;
            }
            buf.content[8].bg = BLUE;
            part_ground(&mut buf, Rect::new(0, 0, 8, 1));
            assert_eq!(buf.content[8].bg, BLUE, "outside the area");
            buf.content[..8].iter().map(|c| c.bg).collect::<Vec<_>>()
        };
        assert_eq!(
            parted([CYAN, CYAN, PLAIN, BLUE, BLUE, BLUE, BLUE, BLUE]),
            [CYAN, CYAN, BLUE, PLAIN, PLAIN, PLAIN, PLAIN, PLAIN]
        );
        let quarter = [PLAIN, PLAIN, CYAN, BLUE, BLUE, BLUE, BLUE, BLUE];
        assert_eq!(parted(quarter), quarter);
        // As common as each other: the first drawn is the screen's.
        assert_eq!(
            parted([CYAN, BLUE, CYAN, BLUE, CYAN, BLUE, CYAN, BLUE]),
            [PLAIN, BLUE, PLAIN, BLUE, PLAIN, BLUE, PLAIN, BLUE]
        );
    }

    #[test]
    fn resolve_precedence_cli_beats_config_beats_env() {
        // CLI wins over everything.
        assert_eq!(
            resolve(
                ColorMode::Ansi256,
                ColorMode::TrueColor,
                Some("truecolor"),
                false,
                false
            ),
            ColorDepth::Ansi256
        );
        // CLI Auto → fall back to config.
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::TrueColor, None, false, false),
            ColorDepth::TrueColor
        );
        // Both Auto → env decides.
        assert_eq!(
            resolve(
                ColorMode::Auto,
                ColorMode::Auto,
                Some("truecolor"),
                false,
                false
            ),
            ColorDepth::TrueColor
        );
        assert_eq!(
            resolve(
                ColorMode::Auto,
                ColorMode::Auto,
                Some("24bit"),
                false,
                false
            ),
            ColorDepth::TrueColor
        );
        // Auto with no/other COLORTERM → 256.
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::Auto, None, false, false),
            ColorDepth::Ansi256
        );
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::Auto, Some(""), false, false),
            ColorDepth::Ansi256
        );
    }

    #[test]
    fn resolve_ignores_lying_colorterm_inside_screen() {
        // Screen inherits COLORTERM=truecolor from the outer terminal but can't
        // render 24-bit SGR → auto must drop to 256 despite the claim.
        assert_eq!(
            resolve(
                ColorMode::Auto,
                ColorMode::Auto,
                Some("truecolor"),
                true,
                false
            ),
            ColorDepth::Ansi256
        );
        // But an explicit request is still honoured (screen configured for RGB).
        assert_eq!(
            resolve(
                ColorMode::TrueColor,
                ColorMode::Auto,
                Some("truecolor"),
                true,
                false
            ),
            ColorDepth::TrueColor
        );
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::TrueColor, None, true, false),
            ColorDepth::TrueColor
        );
    }

    /// #2185: no `$COLORTERM` (an SSH login) and a terminal that kept the
    /// 24-bit colour it was asked about → truecolor; no answer → 256.
    #[test]
    fn auto_takes_the_terminals_answer_when_colorterm_says_nothing() {
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::Auto, None, false, true),
            ColorDepth::TrueColor
        );
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::Auto, None, false, false),
            ColorDepth::Ansi256
        );
        // Screen still gets 256, whatever answered.
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::Auto, None, true, true),
            ColorDepth::Ansi256
        );
        // A forced depth ignores the answer.
        assert_eq!(
            resolve(ColorMode::Ansi256, ColorMode::Auto, None, false, true),
            ColorDepth::Ansi256
        );
        assert_eq!(
            resolve(ColorMode::Auto, ColorMode::Ansi256, None, false, true),
            ColorDepth::Ansi256
        );
    }

    /// The terminal is asked only when its answer can matter and the question
    /// reaches the terminal spyc draws on.
    #[test]
    fn the_terminal_is_asked_only_for_auto_with_nothing_to_go_on() {
        let ssh = Hints::default();
        assert!(ssh.asks_terminal(ColorMode::Auto));
        assert!(!ssh.asks_terminal(ColorMode::Ansi256));
        assert!(!ssh.asks_terminal(ColorMode::TrueColor));
        let claimed = Hints {
            colorterm: Some("truecolor".into()),
            ..Hints::default()
        };
        assert!(!claimed.asks_terminal(ColorMode::Auto));
        let other = Hints {
            colorterm: Some("yes".into()),
            ..Hints::default()
        };
        assert!(other.asks_terminal(ColorMode::Auto));
        let multiplexed = Hints {
            multiplexer: true,
            ..Hints::default()
        };
        assert!(!multiplexed.asks_terminal(ColorMode::Auto));
    }

    /// #2185 after `^d`: the spyc a handover starts has no terminal to ask,
    /// so it draws in the depth the session drew in, told it as `COLORTERM`.
    #[test]
    fn a_handed_on_depth_resolves_as_it_was() {
        let answered = Hints {
            answered_24bit: true,
            ..Hints::default()
        };
        for (first, want) in [
            (answered, ColorDepth::TrueColor),
            (Hints::default(), ColorDepth::Ansi256),
        ] {
            let depth = first.resolve(ColorMode::Auto, ColorMode::Auto);
            assert_eq!(depth, want);
            let env = handed_on_env(depth);
            let handed = Hints {
                colorterm: env
                    .iter()
                    .find(|(k, _)| *k == "COLORTERM")
                    .map(|(_, v)| (*v).to_string()),
                ..Hints::default()
            };
            assert_eq!(handed.resolve(ColorMode::Auto, ColorMode::Auto), want);
        }
        // The config the handed spyc reads still wins.
        let handed = Hints {
            colorterm: Some("truecolor".into()),
            ..Hints::default()
        };
        assert_eq!(
            handed.resolve(ColorMode::Auto, ColorMode::Ansi256),
            ColorDepth::Ansi256
        );
    }

    #[test]
    fn hints_resolve_as_their_parts_do() {
        let answered = Hints {
            answered_24bit: true,
            ..Hints::default()
        };
        assert_eq!(
            answered.resolve(ColorMode::Auto, ColorMode::Auto),
            ColorDepth::TrueColor
        );
        let screen = Hints {
            in_screen: true,
            ..answered
        };
        assert_eq!(
            screen.resolve(ColorMode::Auto, ColorMode::Auto),
            ColorDepth::Ansi256
        );
    }

    #[test]
    fn ansi256_maps_only_rgb() {
        // Pure black / white land on the cube endpoints.
        assert_eq!(rgb_to_ansi256(0, 0, 0), 16);
        assert_eq!(rgb_to_ansi256(255, 255, 255), 231);
        // Mid grey prefers the finer greyscale ramp over the cube.
        assert_eq!(rgb_to_ansi256(128, 128, 128), 244);
        // A saturated colour lands in the cube (16..=231), not the grey ramp.
        let idx = rgb_to_ansi256(0x7a, 0xa2, 0xf7);
        assert!((16..=231).contains(&idx), "expected cube index, got {idx}");
    }

    #[test]
    fn each_component_goes_to_the_nearest_cube_level() {
        for v in 0..=u8::MAX {
            let nearest = (0..CUBE_STEPS.len()).min_by_key(|i| CUBE_STEPS[*i].abs_diff(v));
            assert_eq!(Some(nearest_cube_level(v)), nearest, "{v}");
        }
    }

    #[test]
    fn downgrade_passthrough_and_quantize() {
        // TrueColor is always a no-op.
        let rgb = Color::Rgb(10, 20, 30);
        assert_eq!(downgrade(rgb, ColorDepth::TrueColor), rgb);
        // Ansi256 quantizes Rgb but leaves named / indexed / reset alone.
        assert!(matches!(
            downgrade(rgb, ColorDepth::Ansi256),
            Color::Indexed(_)
        ));
        assert_eq!(downgrade(Color::Red, ColorDepth::Ansi256), Color::Red);
        assert_eq!(
            downgrade(Color::Indexed(42), ColorDepth::Ansi256),
            Color::Indexed(42)
        );
        assert_eq!(downgrade(Color::Reset, ColorDepth::Ansi256), Color::Reset);
    }

    #[test]
    fn downgrade_buffer_rewrites_rgb_cells() {
        use ratatui::layout::Rect;
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf.content[0].fg = Color::Rgb(0x7a, 0xa2, 0xf7);
        buf.content[0].bg = Color::Rgb(0x1a, 0x1b, 0x26);
        buf.content[1].fg = Color::Red; // named — untouched

        // No-op path leaves everything as-is.
        let mut same = buf.clone();
        downgrade_buffer(&mut same, ColorDepth::TrueColor);
        assert_eq!(same.content[0].fg, Color::Rgb(0x7a, 0xa2, 0xf7));

        downgrade_buffer(&mut buf, ColorDepth::Ansi256);
        assert!(matches!(buf.content[0].fg, Color::Indexed(_)));
        assert!(matches!(buf.content[0].bg, Color::Indexed(_)));
        assert_eq!(buf.content[1].fg, Color::Red);
    }
}
