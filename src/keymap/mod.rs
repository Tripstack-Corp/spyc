//! Key sequence resolution.
//!
//! Handles counts (e.g. `5j`), motion/verb keys, vi-style marks (`m{a-z}` /
//! `'{a-z}`), search (`/`, `n`), and user-defined maps from `.spycrc` (parsed
//! by the `config::dsl` module). Operators (e.g. `d{motion}`) are not modelled.
//! The rows of an object's menu (`.`, `^a .`, a right-click) are `menu`'s, and
//! the key each names under the user's bindings is `live_key`'s; the few keys
//! the prompt row and `?` name for each view are `view_keys`'s.

pub mod action;
pub mod live_key;
pub mod menu;
pub mod resolver;
pub mod user;
pub mod view_keys;

pub use action::Tier;
pub use action::{Action, ProjectAction};
pub use resolver::{ChordEntry, Fork, HintGroup, KeyFacts, PanePrefix, Resolver, ResolverOutcome};
pub use user::{BoundAction, UserKeymap};

/// Whether `key` is `^\`, however the terminal sends it. With the kitty
/// keyboard protocol it is `Ctrl+\`; without, the byte 0x1c, which crossterm
/// reads as `Ctrl+4` and another reader may pass on as it is.
pub const fn is_ctrl_backslash(key: crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    match key.code {
        KeyCode::Char('\\' | '4') => key.modifiers.contains(KeyModifiers::CONTROL),
        KeyCode::Char('\x1c') => true,
        _ => false,
    }
}
