//! User-supplied keymap bindings — the target of `.spycrc` parsing.
//!
//! A user binding marries a `KeyChord` (how the binding is triggered) to a
//! `BoundAction` (what to do). For a key that doesn't complete a pending
//! chord, the `Resolver` consults the user table first; if nothing matches,
//! it falls back to the built-in defaults.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::action::Action;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyChord {
    /// Plain character: `f`, `;`, `!`, `H`.
    Char(char),
    /// Control + letter: `^P`, `^W`.
    Ctrl(char),
    /// Named keys: `<Enter>`, `<F1>`, `<Up>`, …
    Named(NamedKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Enter,
    Space,
    Tab,
    Backspace,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Fn(u8),
}

impl NamedKey {
    fn display(self) -> String {
        match self {
            Self::Enter => "Enter".into(),
            Self::Space => "Space".into(),
            Self::Tab => "Tab".into(),
            Self::Backspace => "Backspace".into(),
            Self::Esc => "Esc".into(),
            Self::Up => "Up".into(),
            Self::Down => "Down".into(),
            Self::Left => "Left".into(),
            Self::Right => "Right".into(),
            Self::Home => "Home".into(),
            Self::End => "End".into(),
            Self::PageUp => "PageUp".into(),
            Self::PageDown => "PageDown".into(),
            Self::Fn(n) => format!("F{n}"),
        }
    }

    const fn code(self) -> KeyCode {
        match self {
            Self::Enter => KeyCode::Enter,
            Self::Space => KeyCode::Char(' '),
            Self::Tab => KeyCode::Tab,
            Self::Backspace => KeyCode::Backspace,
            Self::Esc => KeyCode::Esc,
            Self::Up => KeyCode::Up,
            Self::Down => KeyCode::Down,
            Self::Left => KeyCode::Left,
            Self::Right => KeyCode::Right,
            Self::Home => KeyCode::Home,
            Self::End => KeyCode::End,
            Self::PageUp => KeyCode::PageUp,
            Self::PageDown => KeyCode::PageDown,
            Self::Fn(n) => KeyCode::F(n),
        }
    }
}

impl KeyChord {
    /// Human-readable rendering, suitable for help output. Matches the
    /// DSL `map` syntax the user wrote in `.spycrc.toml`.
    pub fn display(&self) -> String {
        match self {
            Self::Char(c) => c.to_string(),
            Self::Ctrl(c) => format!("^{}", c.to_ascii_uppercase()),
            Self::Named(n) => format!("<{}>", n.display()),
        }
    }

    /// Returns true iff `ev` would normally trigger this chord.
    pub fn matches(&self, ev: &KeyEvent) -> bool {
        match self {
            Self::Char(c) => {
                !ev.modifiers.contains(KeyModifiers::CONTROL) && ev.code == KeyCode::Char(*c)
            }
            Self::Ctrl(c) => {
                ev.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(ev.code,
                        KeyCode::Char(k) if k.eq_ignore_ascii_case(c))
            }
            Self::Named(n) => ev.code == n.code(),
        }
    }

    /// The press that triggers this chord.
    const fn press(&self) -> KeyEvent {
        match self {
            Self::Char(c) => KeyEvent::new(KeyCode::Char(*c), KeyModifiers::NONE),
            Self::Ctrl(c) => KeyEvent::new(KeyCode::Char(*c), KeyModifiers::CONTROL),
            Self::Named(n) => KeyEvent::new(n.code(), KeyModifiers::NONE),
        }
    }
}

/// What happens when a user binding fires.
///
/// Simple actions (quit, up, pick) just carry the `Action` enum. Actions
/// with inline data — `unix "cmd %"`, `patternpick =*.rs`, `jump =~/src` —
/// carry the string payload so the App can dispatch appropriately without
/// re-parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundAction {
    Plain(Action),
    UnixCmd(String),
    PatternPick(String),
    Jump(String),
    ToggleMaskFixed(u8),
    /// `map KEY command <name [args]>` — run a `:` command on keypress (e.g.
    /// `command graveyard`). The string is dispatched exactly like typed `:`
    /// input, so it can reach the `:!`/`:;` shell symbols — which is why this
    /// is [`is_executing`](Self::is_executing) (only the user's own config
    /// files may bind it). Lets a user re-bind any feature that ships only as a `:`
    /// command (graveyard, activity, …).
    Command(String),
    /// `map KEY lua <name>` — run the Lua script `<config_root>/lua/<name>.lua`
    /// on keypress. Runs arbitrary code, so it's
    /// [`is_executing`](Self::is_executing) (only `$HOME` config may bind it; a
    /// project `.spycrc.toml` cannot).
    Lua(String),
    /// `map KEY prompt <name>` — type the `[prompts]` template `<name>` into
    /// the active pane tab. [`is_executing`](Self::is_executing): a project
    /// `.spycrc.toml` binding one would let a repo decide what gets typed at
    /// your agent.
    Prompt(String),
}

impl BoundAction {
    /// Whether it does what `action` does. A mask's toggle has two ways to be written.
    pub fn fires(&self, action: &Action) -> bool {
        match self {
            Self::Plain(a) => a == action,
            Self::ToggleMaskFixed(n) => *action == Action::ToggleMask(*n),
            _ => false,
        }
    }

    /// Short human description for the help overlay.
    pub fn describe(&self) -> String {
        match self {
            Self::Plain(a) => a.describe().to_string(),
            Self::UnixCmd(cmd) => format!("shell: {cmd}"),
            Self::PatternPick(pat) => format!("pick pattern {pat}"),
            Self::Jump(path) => format!("jump to {path}"),
            Self::ToggleMaskFixed(n) => format!("toggle mask {n}"),
            Self::Command(cmd) => format!(":{cmd}"),
            Self::Lua(name) => format!("lua: {name}"),
            Self::Prompt(name) => format!("prompt: {name}"),
        }
    }

    /// True for bindings that, on a single keypress, run a shell command, act
    /// on an arbitrary baked-in path or type text at an agent — the
    /// capabilities an untrusted project-local `.spycrc.toml` must not be able
    /// to introduce (see `Config::load_default`). `Command` dispatches
    /// arbitrary `:` input, including the `:!`/`:;` shell symbols, and
    /// `Prompt` types a template at an agent. A `Plain` built-in action is
    /// executing only when it [writes to a pane](Action::writes_to_pane); the
    /// copy/move/remove *prompts* carry no payload (the user still types the
    /// target), and `PatternPick`/`ToggleMaskFixed` are harmless.
    pub const fn is_executing(&self) -> bool {
        match self {
            Self::UnixCmd(_)
            | Self::Jump(_)
            | Self::Command(_)
            | Self::Lua(_)
            | Self::Prompt(_) => true,
            Self::Plain(a) => a.writes_to_pane(),
            Self::PatternPick(_) | Self::ToggleMaskFixed(_) => false,
        }
    }

    /// Whether it may take something of the user's away ([`Action::throws_away`]). What a
    /// command or a script does isn't known, so each may.
    pub const fn may_throw_away(&self) -> bool {
        match self {
            Self::Plain(action) => action.throws_away(),
            Self::UnixCmd(_) | Self::Command(_) | Self::Lua(_) => true,
            Self::PatternPick(_) | Self::Jump(_) | Self::ToggleMaskFixed(_) | Self::Prompt(_) => {
                false
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserBinding {
    pub chord: KeyChord,
    pub action: BoundAction,
}

/// A lookup table used by the resolver. Later entries override earlier
/// ones (so a project config can rebind a key the user config already set).
#[derive(Debug, Default, Clone)]
pub struct UserKeymap {
    entries: Vec<UserBinding>,
}

impl UserKeymap {
    pub const fn from_bindings(bindings: Vec<UserBinding>) -> Self {
        Self { entries: bindings }
    }

    /// Keep only the bindings `keep` accepts.
    pub fn retain(&mut self, keep: impl FnMut(&UserBinding) -> bool) {
        self.entries.retain(keep);
    }

    /// Append a binding so it wins over earlier conflicts (`find` scans in
    /// reverse). Used to install `init.lua`'s `spyc.map` registrations as
    /// synthetic `@map:<idx>` entries on top of the loaded config.
    pub fn push(&mut self, binding: UserBinding) {
        self.entries.push(binding);
    }

    /// Iterate over the bindings in the order they were declared. Used by
    /// the help overlay so the user sees their own `.spycrc` entries.
    pub fn iter(&self) -> std::slice::Iter<'_, UserBinding> {
        self.entries.iter()
    }

    /// The key bound to `action`, the last one where there are several; not one
    /// a later binding took for something else.
    pub fn key_for(&self, action: &Action) -> Option<&KeyChord> {
        self.entries.iter().rev().map(|b| &b.chord).find(|chord| {
            let bound = self.find(&chord.press());
            bound.is_some_and(|bound| bound.fires(action))
        })
    }

    pub fn find(&self, ev: &KeyEvent) -> Option<&BoundAction> {
        // Iterate in reverse so that later bindings win on conflicts.
        for b in self.entries.iter().rev() {
            if b.chord.matches(ev) {
                return Some(&b.action);
            }
        }
        None
    }
}
