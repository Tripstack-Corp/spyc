//! What names the terminal spyc draws on: the few variables a terminal, tmux
//! or GNU screen sets for the programs started in it, which spyc goes by for
//! its image protocol, tmux's passthrough and its colours.
//!
//! A plain spyc is started in its terminal, so its own environment names it.
//! A session in its own jar is attached to from others (#1864): `spyc attach`
//! leaves its own there for the session's spyc
//! (`pane::jar::session::name_terminal`), which takes it as each terminal
//! attaches ([`attached`]). One whose `spyc attach` left none, an older one,
//! is taken for the terminal spyc started in.

use std::sync::{PoisonError, RwLock};

use ratatui_image::picker::ProtocolType;

/// The variables that name a terminal, and `NO_COLOR`, which says how the
/// person at it wants it drawn on.
const VARS: [&str; 10] = [
    "TERM",
    "TERM_PROGRAM",
    "LC_TERMINAL",
    "COLORTERM",
    "NO_COLOR",
    "TMUX",
    "STY",
    "WEZTERM_EXECUTABLE",
    "KONSOLE_VERSION",
    "ITERM_SESSION_ID",
];

/// A terminal by its [`VARS`], those that are set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named(Vec<(String, String)>);

/// The terminal attached to spyc's own jar, once one has named itself.
struct Attached {
    named: Named,
    /// It said it draws 24-bit colour.
    answered_24bit: bool,
}

static ATTACHED: RwLock<Option<Attached>> = RwLock::new(None);

/// The terminal attached now is `named`; `None`, that it didn't say.
pub fn attached(named: Option<Named>) {
    *ATTACHED.write().unwrap_or_else(PoisonError::into_inner) = named.map(|named| Attached {
        named,
        answered_24bit: false,
    });
}

/// The terminal attached now said whether it draws 24-bit colour.
pub(super) fn answered_24bit(yes: bool) {
    if let Some(at) = &mut *ATTACHED.write().unwrap_or_else(PoisonError::into_inner) {
        at.answered_24bit = yes;
    }
}

/// The terminal spyc draws on.
pub(super) fn now() -> Named {
    ATTACHED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or_else(Named::of_process, |at| at.named.clone())
}

/// Whether the terminal spyc draws on is tmux: an escape sequence for the
/// terminal outside it goes through its passthrough.
pub fn in_tmux() -> bool {
    now().in_tmux()
}

/// Whether an image goes through tmux's passthrough.
pub fn images_in_tmux() -> bool {
    now().images_in_tmux()
}

/// Whether an image kept by its id outlasts a clear of the screen.
pub(super) fn keeps_images_over_a_clear() -> bool {
    now().keeps_images_over_a_clear()
}

/// Give a program about to start on spyc's terminal that terminal's
/// `COLORTERM`, or none (#2234). When spyc's own environment names the
/// terminal, the program inherits it.
pub fn give_colorterm(cmd: &mut std::process::Command) {
    let terminals = ATTACHED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|at| at.named.colorterm(at.answered_24bit));
    match terminals {
        Some(Some(colorterm)) => cmd.env("COLORTERM", colorterm),
        Some(None) => cmd.env_remove("COLORTERM"),
        None => cmd,
    };
}

/// Have tmux pass images and queries on to the terminal outside it, when
/// this process is in one: `ratatui-image` asks that of tmux as it looks.
pub fn have_tmux_pass_on() {
    let _ = ratatui_image::picker::Picker::halfblocks();
}

impl Named {
    /// The terminal this process was started in.
    pub fn of_process() -> Self {
        Self::from_vars(|var| std::env::var(var).ok())
    }

    fn from_vars(get: impl Fn(&str) -> Option<String>) -> Self {
        Self(
            VARS.iter()
                .filter_map(|var| Some(((*var).to_string(), get(var)?)))
                .filter(|(_, value)| !value.chars().any(char::is_control))
                .collect(),
        )
    }

    /// A line for each variable, `NAME=value`.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (var, value) in &self.0 {
            text.extend([var.as_str(), "=", value.as_str(), "\n"]);
        }
        text
    }

    /// What [`Self::to_text`] wrote. A line it wouldn't is passed over.
    pub fn from_text(text: &str) -> Self {
        Self::from_vars(|var| {
            text.lines()
                .filter_map(|line| line.split_once('='))
                .find(|(k, _)| *k == var)
                .map(|(_, v)| v.to_string())
        })
    }

    fn var(&self, var: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == var)
            .map(|(_, v)| v.as_str())
    }

    /// Whether `var` is set, to anything but nothing.
    fn says(&self, var: &str) -> bool {
        self.var(var).is_some_and(|v| !v.is_empty())
    }

    fn in_tmux(&self) -> bool {
        self.var("TMUX").is_some()
    }

    /// tmux as `ratatui-image` tells it, over SSH too: by its name, not by
    /// its socket's.
    pub(super) fn images_in_tmux(&self) -> bool {
        self.var("TERM").is_some_and(|t| t.starts_with("tmux"))
            || self.var("TERM_PROGRAM") == Some("tmux")
    }

    /// Kitty or Ghostty, with no tmux or GNU screen in between. By the protocol
    /// `ESC[2J` "should also clear all images", but every release of both leaves
    /// one that is placed for placeholder cells, as `ratatui-image` places it.
    /// Nothing tells spyc when tmux is shown in another terminal.
    fn keeps_images_over_a_clear(&self) -> bool {
        let term = self.var("TERM").unwrap_or_default();
        let known = ["xterm-kitty", "xterm-ghostty"].contains(&term)
            || self.var("TERM_PROGRAM") == Some("ghostty");
        known && !self.images_in_tmux() && !self.in_tmux() && self.var("STY").is_none()
    }

    /// WezTerm or Konsole, which draw neither kitty's images nor sixel well.
    pub(super) fn no_kitty_or_sixel(&self) -> bool {
        self.says("WEZTERM_EXECUTABLE") || self.says("KONSOLE_VERSION")
    }

    pub(super) fn is_iterm2(&self) -> bool {
        ["TERM_PROGRAM", "LC_TERMINAL"]
            .iter()
            .any(|var| self.var(var).is_some_and(|v| v.contains("iTerm")))
    }

    /// The image protocol these variables name, for a terminal that answered
    /// for none: `ratatui-image`'s own two lists.
    pub(super) fn image_protocol(&self) -> Option<ProtocolType> {
        const SPEAK_ITERM2: [&str; 9] = [
            "iTerm",
            "WezTerm",
            "mintty",
            "vscode",
            "Tabby",
            "Hyper",
            "rio",
            "Bobcat",
            "WarpTerminal",
        ];
        let outside_tmux = self.images_in_tmux()
            && (self.says("ITERM_SESSION_ID") || self.says("WEZTERM_EXECUTABLE"));
        let program = self
            .var("TERM_PROGRAM")
            .is_some_and(|p| SPEAK_ITERM2.iter().any(|name| p.contains(name)));
        (outside_tmux || program || self.is_iterm2()).then_some(ProtocolType::Iterm2)
    }

    /// What they say of the terminal's colours.
    pub(super) fn colours(&self) -> crate::ui::color_depth::Hints {
        let set = |var| self.var(var).is_some();
        let term = self.var("TERM").unwrap_or_default();
        crate::ui::color_depth::Hints {
            colorterm: self.var("COLORTERM").map(String::from),
            in_screen: set("STY") && !set("TMUX"),
            multiplexer: set("STY")
                || set("TMUX")
                || term.starts_with("screen")
                || term.starts_with("tmux"),
            answered_24bit: false,
            no_color: self.says("NO_COLOR"),
        }
    }

    /// The `COLORTERM` a program on this terminal is given: the terminal's
    /// own, or `truecolor` for one that said it draws it.
    fn colorterm(&self, answered_24bit: bool) -> Option<String> {
        let own = self.var("COLORTERM").map(String::from);
        own.or_else(|| answered_24bit.then(|| "truecolor".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(vars: &[(&str, &str)]) -> Named {
        Named::from_vars(|var| {
            vars.iter()
                .find(|(k, _)| *k == var)
                .map(|(_, v)| (*v).to_string())
        })
    }

    /// What `spyc attach` writes is what the session's spyc reads, and a
    /// value that would break a line, or a variable of no use, isn't in it.
    #[test]
    fn a_terminal_named_in_text_is_the_same_terminal() {
        let vars = [
            ("TERM", "tmux-256color"),
            ("TMUX", "/tmp/tmux-501/default,42,0"),
            ("COLORTERM", ""),
            ("ITERM_SESSION_ID", "w0t0p0:A=B"),
        ];
        let one = named(&vars);
        assert_eq!(Named::from_text(&one.to_text()), one);
        assert_eq!(one.0.len(), vars.len(), "every one of them kept");
        let odd = named(&[("TERM", "a\nTMUX=x"), ("STY", "1.pts")]);
        assert_eq!(odd, named(&[("STY", "1.pts")]));
        assert_eq!(Named::from_text("HOME=/x\nno line\n"), Named::default());
    }

    /// iTerm2 is known by either variable, and the terminals that speak its
    /// protocol by their name; tmux says nothing of the one outside it but
    /// what that one left in the environment.
    #[test]
    fn the_image_protocol_is_the_one_the_terminals_name_gives() {
        for (vars, iterm2) in [
            (&[("TERM_PROGRAM", "iTerm.app")][..], true),
            (&[("LC_TERMINAL", "iTerm2")], true),
            (&[("TERM_PROGRAM", "WezTerm")], true),
            (&[("TERM_PROGRAM", "ghostty")], false),
            (&[("ITERM_SESSION_ID", "w0")], false),
            (
                &[("TERM_PROGRAM", "tmux"), ("ITERM_SESSION_ID", "w0")],
                true,
            ),
            (&[("TERM", "tmux-256color")], false),
            (&[], false),
        ] {
            let want = iterm2.then_some(ProtocolType::Iterm2);
            assert_eq!(named(vars).image_protocol(), want, "{vars:?}");
        }
    }

    /// A terminal that isn't known to keep its images is taken not to.
    #[test]
    fn only_kitty_and_ghostty_themselves_keep_an_image_over_a_clear() {
        for (vars, keeps) in [
            (&[("TERM", "xterm-kitty")][..], true),
            (&[("TERM", "xterm-ghostty")], true),
            (
                &[("TERM", "xterm-256color"), ("TERM_PROGRAM", "ghostty")],
                true,
            ),
            (&[("TERM", "xterm-256color")], false),
            (&[("TERM", "tmux-256color")], false),
            (&[("TERM", "xterm-kitty"), ("TMUX", "/tmp/x,1,0")], false),
            (
                &[
                    ("TERM", "screen"),
                    ("TERM_PROGRAM", "ghostty"),
                    ("STY", "1.x"),
                ],
                false,
            ),
            (&[], false),
        ] {
            assert_eq!(named(vars).keeps_images_over_a_clear(), keeps, "{vars:?}");
        }
    }

    /// #2234: a program is told what its terminal claims, else what it
    /// answered, else nothing.
    #[test]
    fn a_program_is_told_the_colours_of_its_terminal() {
        let claims = named(&[("COLORTERM", "24bit")]);
        assert_eq!(claims.colorterm(true).as_deref(), Some("24bit"));
        let silent = named(&[]);
        assert_eq!(silent.colorterm(true).as_deref(), Some("truecolor"));
        assert_eq!(silent.colorterm(false), None);
    }
}
