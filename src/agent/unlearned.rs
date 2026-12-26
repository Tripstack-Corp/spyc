//! What spyc says of a codex or zot tab it starts fresh because it never
//! learned the tab's conversation (#2680). Neither is resumed with its last one
//! (`codex resume --last`, `zot --continue`): that is whichever tab in the
//! directory wrote last. codex's is known once its rollout is matched; zot
//! tells nobody its session, so spyc knows only one its command names.

use crate::state::sessions::AgentKind;

/// How a person in the agent goes back to a conversation.
const fn way_back(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Codex => "/resume in codex",
        AgentKind::Zot => "/sessions in zot",
        _ => "its own list of sessions",
    }
}

/// Why one tab of `kind` starts fresh, and the way back.
pub fn why(kind: AgentKind) -> String {
    format!(
        "spyc can't tell which conversation was its own ({} goes back to one)",
        way_back(kind)
    )
}

/// One line for all the tabs of `kinds` a restore starts fresh.
pub fn several(kinds: &[AgentKind]) -> Option<String> {
    let mut ways: Vec<&str> = Vec::new();
    for way in kinds.iter().copied().map(way_back) {
        if !ways.contains(&way) {
            ways.push(way);
        }
    }
    ways.sort_unstable();
    (!kinds.is_empty()).then(|| {
        format!(
            "{} tab(s) start fresh: spyc can't tell which conversations were their own \
             ({} goes back to one)",
            kinds.len(),
            ways.join(" or ")
        )
    })
}
