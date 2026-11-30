//! A jar's answer to which process group turned the kitty keyboard flags on,
//! which a tab taken back asks on a thread of its own (`take::ask_kitty_owner`),
//! so a busy jar never holds the tab's return. `None` from a jar with none
//! on, or too old to say, leaves the pane to take the group in front.

/// Where the jar's answer lands. Closed with nothing sent: no answer.
pub type KittyOwnerAnswer = std::sync::mpsc::Receiver<Option<u32>>;

/// The pane's wake, for the thread that asks its jar about the kitty flags.
pub type KittyWake = std::sync::Arc<std::sync::OnceLock<crate::pane::PaneWake>>;

/// The group `fields`, a jar's description, names as the kitty keyboard
/// flags' owner.
pub(super) fn kitty_owner_of(fields: &[(String, String)]) -> Option<u32> {
    fields
        .iter()
        .find(|(k, _)| k == spyc_jar::state::KITTY_OWNER)
        .and_then(|(_, v)| v.parse().ok())
}
