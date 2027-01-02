//! Runtime colour theme.
//!
//! The default palette is inspired by Tokyo Night — tuned for dark terminal
//! backgrounds. We use true-colour RGB values; ratatui will map them to the
//! closest 256-colour on terminals that don't speak 24-bit.
//!
//! Users can override individual colours via `[colors]` in `.spycrc.toml`.
//! A value it can't read keeps the default, and loading the config names it.

use ratatui::style::{Color, Modifier, Style};

use crate::config::ColorOverrides;

/// spyc's "spice heat" palette — the warm pepper→ember→orange→spark ramp shared
/// by the Working activity dot's breathing pulse, the visual-bell border sweep,
/// the cooking pepper and the git-view loader, so all read as the same heat
/// rather than unrelated colour stories.
pub const SPICE_HEAT: [(u8, u8, u8); 4] = [
    (0xE0, 0x32, 0x22), // pepper red
    (0xF4, 0x62, 0x12), // ember
    (0xFF, 0x95, 0x12), // orange
    (0xFF, 0xC4, 0x36), // spark
];

/// The mark of what is on a production host, a tab, an agent or a file
/// ([`Theme::production`]). It is one cell wide, and no emoji.
pub const PROD: &str = "\u{25b2}";
/// The cells [`PROD`] is drawn in.
pub const PROD_WIDTH: usize = 1;

/// Runtime colour theme. Every field corresponds to a named colour that can be
/// overridden by the user's `.spycrc.toml` `[colors]` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub dir: Color,
    pub exec: Color,
    pub symlink: Color,
    pub file: Color,
    pub other: Color,
    pub cursor_bg: Color,
    pub cursor_bg_dim: Color,
    pub cursor_fg: Color,
    pub pick: Color,
    pub take: Color,
    pub status_user: Color,
    pub status_path: Color,
    pub status_suffix: Color,
    pub prompt_prefix: Color,
    /// Border colour for centred pop-up overlays (the which-key chord hint,
    /// the harpoon menu). Deliberately *not* `prompt_prefix`: the frame chrome
    /// (active pane divider, tab line) is amber `prompt_prefix`, so a popup
    /// sharing that colour blends into the frame beneath it. A distinct accent
    /// reads as "this floats above everything else."
    pub popup_border: Color,
    pub empty_marker: Color,
    /// Background tint for rows that are about to be deleted by an
    /// active `RemoveConfirm` prompt. Stronger than the cursor /
    /// pick tints so it reads as "consequence" — the user can see
    /// exactly which files the next `y` keystroke will affect.
    /// Drawn over cursor / pick / mark styling.
    pub delete_warning: Color,
    /// Foreground for added (`+`) lines in the diff/show renderer (the
    /// gutter glyph + the unknown-language fallback text). Syntax-highlighted
    /// lines keep their language colours; only the row background is tinted.
    pub diff_add_fg: Color,
    /// Foreground for removed (`-`) lines in the diff/show renderer.
    pub diff_del_fg: Color,
    /// Row background tint behind added lines (overlaid on the syntect fg, so
    /// language colours survive). A dim wash — the brighter `diff_add_word_bg`
    /// marks the actually-changed tokens. Dropped in `mono`.
    pub diff_add_bg: Color,
    /// Row background tint behind removed lines. Dropped in `mono`.
    pub diff_del_bg: Color,
    /// Brighter background for the *changed tokens* within a modified added
    /// line (word-level highlight over the dim `diff_add_bg` wash). Dropped in
    /// `mono`.
    pub diff_add_word_bg: Color,
    /// Brighter background for the changed tokens within a modified removed
    /// line. Dropped in `mono`.
    pub diff_del_word_bg: Color,
    /// Foreground for hunk headers (`@@ -a,b +c,d @@`).
    pub diff_hunk_fg: Color,
    /// Foreground for per-file headers (the `status  path` line).
    pub diff_file_fg: Color,
    /// Foreground for low-emphasis metadata (binary/submodule notes, the
    /// `show` commit header's Author/Date labels, truncation banner).
    pub diff_meta_fg: Color,
    /// When true, all colours fall back to terminal defaults. Used by the
    /// `C` (colortoggle) action — the cursor row falls back to reverse
    /// video so the selection is still visible.
    pub mono: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            dir: Color::Rgb(0x7a, 0xa2, 0xf7),           // soft blue
            exec: Color::Rgb(0x9e, 0xce, 0x6a),          // soft green
            symlink: Color::Rgb(0xbb, 0x9a, 0xf7),       // lavender
            file: Color::Rgb(0xc0, 0xca, 0xf5),          // near-white
            other: Color::Rgb(0x54, 0x5c, 0x7e),         // dim slate
            cursor_bg: Color::Rgb(0xb8, 0x5c, 0x4a),     // warm terracotta
            cursor_bg_dim: Color::Rgb(0x3b, 0x40, 0x61), // muted indigo (unfocused)
            cursor_fg: Color::Rgb(0xff, 0xff, 0xff),     // pure white
            pick: Color::Rgb(0xe0, 0xaf, 0x68),          // amber
            take: Color::Rgb(0x73, 0xda, 0xca),          // teal
            status_user: Color::Rgb(0xbb, 0x9a, 0xf7),   // lavender
            status_path: Color::Rgb(0xc0, 0xca, 0xf5),
            status_suffix: Color::Rgb(0x56, 0x5f, 0x89),
            prompt_prefix: Color::Rgb(0xe0, 0xaf, 0x68),
            popup_border: Color::Rgb(0xbb, 0x9a, 0xf7), // lavender — distinct from the amber chrome
            empty_marker: Color::Rgb(0x56, 0x5f, 0x89),
            delete_warning: Color::Rgb(0x80, 0x1e, 0x1e), // deep crimson
            diff_add_fg: Color::Rgb(0x9e, 0xce, 0x6a),    // green (matches exec)
            diff_del_fg: Color::Rgb(0xf7, 0x76, 0x8e),    // soft red
            diff_add_bg: Color::Rgb(0x12, 0x26, 0x19),    // dim green line wash
            diff_del_bg: Color::Rgb(0x2a, 0x16, 0x1b),    // dim red line wash
            diff_add_word_bg: Color::Rgb(0x2b, 0x60, 0x3a), // bright green changed-token
            diff_del_word_bg: Color::Rgb(0x6b, 0x27, 0x33), // bright red changed-token
            diff_hunk_fg: Color::Rgb(0x7d, 0xcf, 0xff),   // cyan
            diff_file_fg: Color::Rgb(0x7a, 0xa2, 0xf7),   // soft blue
            diff_meta_fg: Color::Rgb(0x56, 0x5f, 0x89),   // dim slate
            mono: false,
        }
    }
}

impl Theme {
    /// Return a copy with `mono` flipped — flipping between the coloured
    /// palette and a terminal-defaults look.
    pub fn toggled(&self) -> Self {
        let mut copy = self.clone();
        copy.mono = !self.mono;
        copy
    }

    /// `under` marked with the background `bg`. In mono a background may be
    /// drawn as reverse video, all of them alike, so a mark over a background
    /// also turns reverse video over: the two then differ
    /// (`color_depth::strip_buffer`).
    pub fn mark(&self, under: Style, bg: Color) -> Style {
        let marked = under.bg.is_some_and(|b| b != Color::Reset);
        let style = under.bg(bg);
        if !self.mono || !marked {
            style
        } else if style.add_modifier.contains(Modifier::REVERSED) {
            style.remove_modifier(Modifier::REVERSED)
        } else {
            style.add_modifier(Modifier::REVERSED)
        }
    }

    /// The mark of a production host ([`PROD`], and its word in `Space h`), in
    /// a calm colour: red and amber say that something is wrong. In mono, reverse
    /// video.
    pub fn production(&self) -> Style {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        if self.mono {
            bold.add_modifier(Modifier::REVERSED)
        } else {
            bold.fg(self.symlink)
        }
    }

    /// The underline that in mono parts two marks whose backgrounds do it in
    /// colour: the cursor's row from a selected one. None in colour.
    pub const fn mono_underline(&self) -> Modifier {
        if self.mono {
            Modifier::UNDERLINED
        } else {
            Modifier::empty()
        }
    }

    /// A project's label held down to be dragged (#2871): dark text
    /// on amber, underlined, which the label in view never is. In mono,
    /// reverse video and the underline.
    pub fn held_label(&self) -> Style {
        let marked = Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        if self.mono {
            marked.add_modifier(Modifier::REVERSED)
        } else {
            marked.bg(self.pick).fg(self.cursor_bg_dim)
        }
    }

    /// A tab's label held down on the divider (#2871), where the tab in view is
    /// filled with amber, or in mono reversed: another fill, dark text on teal,
    /// underlined, and in mono none, the name bold and underlined.
    pub fn held_tab(&self) -> Style {
        let marked = Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
        if self.mono {
            marked
        } else {
            marked.bg(self.take).fg(self.cursor_bg_dim)
        }
    }

    /// The background of an agent's glyph in a held label: dark, as no
    /// glyph's colour reads on the amber.
    pub const fn held_glyph_bg(&self) -> Option<Color> {
        if self.mono {
            None
        } else {
            Some(self.cursor_bg_dim)
        }
    }

    /// Apply user overrides from the config. A colour that can't be read
    /// leaves the default in place; the config's load warns of it.
    pub fn with_overrides(mut self, overrides: &ColorOverrides) -> Self {
        macro_rules! apply {
            ($field:ident) => {
                if let Some(ref s) = overrides.$field {
                    if let Some(c) = parse_color(s) {
                        self.$field = c;
                    }
                }
            };
        }
        apply!(dir);
        apply!(exec);
        apply!(symlink);
        apply!(file);
        apply!(other);
        apply!(cursor_bg);
        apply!(cursor_fg);
        apply!(pick);
        apply!(take);
        apply!(status_user);
        apply!(status_path);
        apply!(status_suffix);
        apply!(prompt_prefix);
        apply!(popup_border);
        apply!(delete_warning);
        apply!(diff_add_fg);
        apply!(diff_del_fg);
        apply!(diff_add_bg);
        apply!(diff_del_bg);
        apply!(diff_add_word_bg);
        apply!(diff_del_word_bg);
        apply!(diff_hunk_fg);
        apply!(diff_file_fg);
        apply!(diff_meta_fg);
        self
    }

    pub fn dir_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.dir).add_modifier(Modifier::BOLD)
        }
    }

    pub fn exec_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.exec).add_modifier(Modifier::BOLD)
        }
    }

    pub fn symlink_style(&self) -> Style {
        if self.mono {
            Style::default()
        } else {
            Style::default().fg(self.symlink)
        }
    }

    pub fn file_style(&self) -> Style {
        if self.mono {
            Style::default()
        } else {
            Style::default().fg(self.file)
        }
    }

    pub fn other_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.other)
        }
    }

    pub fn pick_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.pick).add_modifier(Modifier::BOLD)
        }
    }

    pub fn take_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.take).add_modifier(Modifier::BOLD)
        }
    }
}

/// Diff / show / blame renderer styles. In their own impl block grouping the
/// diff-view colour logic; consumed by the `diff_render` and `blame_render`
/// modules (driven into the pager by the git-view session).
/// All mono-aware: in `mono` the +/- distinction is carried by the gutter
/// glyph + BOLD rather than colour, and row backgrounds are dropped (honouring
/// the `C` colortoggle).
impl Theme {
    /// Style for a per-file header line (`status  path`).
    pub fn diff_file_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(self.diff_file_fg)
                .add_modifier(Modifier::BOLD)
        }
    }

    /// Style for a hunk header (`@@ -a,b +c,d @@`).
    pub fn diff_hunk_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.diff_hunk_fg)
        }
    }

    /// Style for low-emphasis metadata (binary/submodule notes, the `show`
    /// commit header's Author/Date labels, the truncation banner).
    pub fn diff_meta_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.diff_meta_fg)
        }
    }

    /// Style for a diff that *failed* to build (a [`DiffKind::Error`] line) —
    /// the soft-red removal colour plus bold so a broken diff stands out from
    /// the dim metadata of a binary/submodule note. Bold-only in `mono`.
    ///
    /// [`DiffKind::Error`]: crate::git::model::DiffKind::Error
    pub fn diff_error_style(&self) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(self.diff_del_fg)
                .add_modifier(Modifier::BOLD)
        }
    }

    /// Gutter-glyph style for an added (`is_add`) or removed line. The glyph
    /// carries the meaning in `mono`; in colour it also gets the +/- colour.
    pub fn diff_gutter_style(&self, is_add: bool) -> Style {
        if self.mono {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(if is_add {
                self.diff_add_fg
            } else {
                self.diff_del_fg
            })
        }
    }

    /// Row-background tint for an added (`is_add`) or removed line, or `None`
    /// in `mono` (where the gutter glyph carries the distinction).
    pub const fn diff_row_bg(&self, is_add: bool) -> Option<Color> {
        if self.mono {
            None
        } else if is_add {
            Some(self.diff_add_bg)
        } else {
            Some(self.diff_del_bg)
        }
    }

    /// Brighter background for the changed tokens within a modified added
    /// (`is_add`) or removed line — the word-level highlight over the dim
    /// [`Self::diff_row_bg`] wash. `None` in `mono` (no word highlight).
    pub const fn diff_word_bg(&self, is_add: bool) -> Option<Color> {
        if self.mono {
            None
        } else if is_add {
            Some(self.diff_add_word_bg)
        } else {
            Some(self.diff_del_word_bg)
        }
    }

    /// Fallback text style for a +/- line when syntax highlighting is
    /// unavailable (unknown language). Context falls back to the terminal
    /// default (`Style::default()`).
    pub fn diff_text_style(&self, is_add: bool) -> Style {
        if self.mono {
            Style::default()
        } else {
            Style::default().fg(if is_add {
                self.diff_add_fg
            } else {
                self.diff_del_fg
            })
        }
    }
}

/// Parse a colour string. Accepts:
/// - Hex `#rrggbb` (6 hex digits) -> `Color::Rgb`
/// - Short hex `#rgb` (3 hex digits) -> expand each digit, e.g. `#abc` = `#aabbcc`
/// - Named colours (case-insensitive): `black`, `red`, `green`, `yellow`,
///   `blue`, `magenta`/`purple`, `cyan`, `white`, `gray`/`grey`/`dark_gray`,
///   and `light_*` versions.
pub fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex(hex);
    }
    parse_named(&s.to_ascii_lowercase())
}

fn parse_hex(hex: &str) -> Option<Color> {
    // The byte ranges below would cut a character of more than one byte.
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color::Rgb(r, g, b))
        }
        3 => {
            let chars: Vec<u8> = hex
                .chars()
                .map(|c| {
                    let mut buf = [0u8; 4];
                    let s = c.encode_utf8(&mut buf);
                    u8::from_str_radix(s, 16).ok()
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Color::Rgb(chars[0] * 17, chars[1] * 17, chars[2] * 17))
        }
        _ => None,
    }
}

fn parse_named(name: &str) -> Option<Color> {
    Some(match name {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" | "purple" => Color::Magenta,
        "cyan" => Color::Cyan,
        "white" => Color::White,
        "gray" | "grey" | "dark_gray" | "dark_grey" => Color::DarkGray,
        "light_red" => Color::LightRed,
        "light_green" => Color::LightGreen,
        "light_yellow" => Color::LightYellow,
        "light_blue" => Color::LightBlue,
        "light_magenta" | "light_purple" => Color::LightMagenta,
        "light_cyan" => Color::LightCyan,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_long() {
        assert_eq!(parse_color("#ff8800"), Some(Color::Rgb(0xff, 0x88, 0x00)));
    }

    #[test]
    fn hex_short() {
        // #abc -> #aabbcc
        assert_eq!(parse_color("#abc"), Some(Color::Rgb(0xaa, 0xbb, 0xcc)));
    }

    /// Six or three bytes after `#` that aren't all ASCII read as no colour,
    /// where a cut inside a character would end spyc (#2793).
    #[test]
    fn hex_of_other_characters_is_no_colour() {
        for text in ["#a€bc", "#é", "#ab€", "#ééé"] {
            assert_eq!(parse_color(text), None, "{text}");
        }
    }

    #[test]
    fn hex_short_digits() {
        // #123 -> #112233
        assert_eq!(parse_color("#123"), Some(Color::Rgb(0x11, 0x22, 0x33)));
    }

    #[test]
    fn named_colors() {
        assert_eq!(parse_color("red"), Some(Color::Red));
        assert_eq!(parse_color("magenta"), Some(Color::Magenta));
        assert_eq!(parse_color("purple"), Some(Color::Magenta));
        assert_eq!(parse_color("gray"), Some(Color::DarkGray));
        assert_eq!(parse_color("grey"), Some(Color::DarkGray));
        assert_eq!(parse_color("dark_gray"), Some(Color::DarkGray));
        assert_eq!(parse_color("light_red"), Some(Color::LightRed));
        assert_eq!(parse_color("light_cyan"), Some(Color::LightCyan));
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(parse_color("RED"), Some(Color::Red));
        assert_eq!(parse_color("Light_Blue"), Some(Color::LightBlue));
        assert_eq!(parse_color("#AABBCC"), Some(Color::Rgb(0xaa, 0xbb, 0xcc)));
    }

    #[test]
    fn unknown_returns_none() {
        assert_eq!(parse_color("chartreuse"), None);
        assert_eq!(parse_color("#zzzzzz"), None);
        assert_eq!(parse_color("#12"), None);
        assert_eq!(parse_color(""), None);
    }

    /// WCAG 2's contrast ratio of two true colours.
    fn contrast(one: Option<Color>, other: Option<Color>) -> f64 {
        let luminance = |colour: Option<Color>| {
            let Some(Color::Rgb(red, green, blue)) = colour else {
                panic!("not a true colour: {colour:?}");
            };
            let linear = |byte: u8| {
                let share = f64::from(byte) / 255.0;
                if share <= 0.039_28 {
                    share / 12.92
                } else {
                    ((share + 0.055) / 1.055).powf(2.4)
                }
            };
            0.0722f64.mul_add(
                linear(blue),
                0.2126f64.mul_add(linear(red), 0.7152 * linear(green)),
            )
        };
        let (lighter, darker) = (luminance(one), luminance(other));
        let (lighter, darker) = (lighter.max(darker), lighter.min(darker));
        (lighter + 0.05) / (darker + 0.05)
    }

    /// A held label's text reads on its amber as text must (4.5:1), and each
    /// glyph an agent's state draws in it reads on the cell under it as a mark
    /// must (3:1): blocked red, done teal, waiting blue and the working dot at
    /// both ends of its breath. The idle grey dot is drawn only on the divider,
    /// beside the label, not in it.
    #[test]
    fn a_held_label_and_its_glyphs_read_on_their_ground() {
        use crate::ui::project_chips::BLOCKED_RED;
        let theme = Theme::default();
        let held = theme.held_label();
        let text = contrast(held.fg, held.bg);
        assert!(text >= 4.5, "text on the amber: {text:.2}");
        let tab = theme.held_tab();
        let text = contrast(tab.fg, tab.bg);
        assert!(text >= 4.5, "text on the teal: {text:.2}");
        let ground = theme.held_glyph_bg().or(held.bg);
        let rgb = |(r, g, b): (u8, u8, u8)| Color::Rgb(r, g, b);
        let glyphs = [
            ("blocked", BLOCKED_RED),
            ("done", theme.take),
            ("waiting", theme.dir),
            ("working, orange", rgb(SPICE_HEAT[2])),
            ("working, spark", rgb(SPICE_HEAT[3])),
        ];
        let poor: Vec<String> = glyphs
            .iter()
            .map(|(name, fg)| (name, contrast(Some(*fg), ground)))
            .filter(|(_, ratio)| *ratio < 3.0)
            .map(|(name, ratio)| format!("{name}: {ratio:.2}"))
            .collect();
        assert!(poor.is_empty(), "glyphs that don't read: {poor:?}");
    }

    #[test]
    fn with_overrides_applies_valid_and_ignores_invalid() {
        let overrides = ColorOverrides {
            dir: Some("#ff0000".to_string()),
            exec: Some("not_a_color".to_string()),
            ..Default::default()
        };
        let theme = Theme::default().with_overrides(&overrides);
        assert_eq!(theme.dir, Color::Rgb(0xff, 0x00, 0x00));
        // exec should remain at default because the override was invalid.
        assert_eq!(theme.exec, Theme::default().exec);
    }
}
