//! The process group a jar says turned the kitty keyboard flags on
//! (`kitty_owner` in its description), which a tab taken back takes as their
//! owner. `None` from a jar with none on, or too old to say, leaves the pane
//! to take the group in front.

/// The group `fields`, a jar's description, names as the kitty keyboard
/// flags' owner.
pub(super) fn kitty_owner_of(fields: &[(String, String)]) -> Option<u32> {
    fields
        .iter()
        .find(|(k, _)| k == spyc_jar::state::KITTY_OWNER)
        .and_then(|(_, v)| v.parse().ok())
}
