//! A session's id and age in the few words a row has room for.

/// A session id as the status bar shows it (`AgentProfile::resolve_short_id`).
/// Keeps the tail, not the head, matching the agent HUD's session cell
/// (`display_truncate_tail`) so the status bar and the HUD read the same
/// session as the same fragment. A codex-style id's leading digits are
/// timestamp-ordered, so two tabs spawned close together can share a head;
/// the tail is where they actually differ.
pub fn short_id(uuid: &str) -> String {
    let chars: Vec<char> = uuid.chars().collect();
    chars[chars.len().saturating_sub(8)..].iter().collect()
}

/// Human-readable relative time: "just now", "5 minutes ago", "2 days ago".
pub fn format_relative_time(epoch_secs: u64) -> String {
    let diff = crate::sysinfo::epoch_secs().saturating_sub(epoch_secs);
    if diff < 10 {
        "just now".to_string()
    } else if diff < 60 {
        format!("{diff} seconds ago")
    } else if diff < 3600 {
        let m = diff / 60;
        format!("{m} minute{} ago", if m == 1 { "" } else { "s" })
    } else if diff < 86400 {
        let h = diff / 3600;
        format!("{h} hour{} ago", if h == 1 { "" } else { "s" })
    } else if diff < 604_800 {
        let d = diff / 86400;
        format!("{d} day{} ago", if d == 1 { "" } else { "s" })
    } else {
        let d = diff / 86400;
        format!("{d} days ago")
    }
}
