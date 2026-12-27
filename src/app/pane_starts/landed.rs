//! A start as it lands: the stand-in it takes the place of, and the tab's
//! state for the pane that does.

use crate::app::Pane;
use crate::pane::jar;
use crate::pane::tabs::{AsGiven, TabInfo};

/// The tab in `tabs` that the start `start` of tab `tab` lands in: its
/// stand-in, never just the first of that id, or a start another tab of its id
/// comes before would be ended as a closed tab's.
pub(super) fn stand_in_of<'a>(
    tabs: &'a mut crate::pane::PaneTabs,
    tab: &str,
    start: &jar::Watch,
) -> Option<&'a mut crate::pane::TabEntry> {
    (tabs.tabs_mut().iter_mut()).find(|e| e.info.id == tab && e.pane.stands_in_for(start))
}

/// The size of the program that landed: the tab's, or the one it was to keep
/// until a look says what runs there (`TabInfo::size_kept`).
pub(super) fn size_landed_tab(
    info: &mut TabInfo,
    pane: &mut Pane,
    start: &jar::Watch,
    size: (u16, u16),
) {
    let has = pane.host.last_size;
    info.size_kept = pane.adopted() && has != size && start.keeps(has);
    if info.size_kept {
        crate::app::shell_agents::schedule_look(info, std::time::Instant::now());
    } else {
        let _ = pane.resize(size.0, size.1);
    }
}

/// What the session's log says of a tab taken back.
pub(super) fn taken_back_note(info: &TabInfo) -> String {
    let given = info.label.as_given(AsGiven::TakenBackNote);
    let name = crate::pane::tabs::shown_label(&crate::pane::tabs::strip_exit_suffix(given));
    format!("{name}: taken back from its jar")
}

/// The tab's state, for the pane that took its stand-in's place: a program
/// taken back, or left to another spyc, is in its conversation already and
/// gets no `/resume`; one started now gets it once its banner has settled.
pub(super) fn settle_landed_tab(info: &mut TabInfo, pane: &Pane, started: bool) {
    use crate::pane::tabs::PendingResumeSend;
    info.label =
        crate::pane::tabs::strip_exit_suffix(info.label.as_given(AsGiven::LandedTabUnmarked))
            .into();
    if !started || pane.adopted() || pane.detached() {
        info.pending_resume_send = None;
    } else if let Some(PendingResumeSend::Text { after, .. }) = &mut info.pending_resume_send {
        *after = std::time::Instant::now() + crate::app::RESTORE_BANNER_SETTLE;
    }
    if info.launched_agent().kind() == crate::state::sessions::AgentKind::Codex
        && info.codex_home.is_none()
    {
        info.codex_home = pane
            .host
            .launch_environment()
            .and_then(|env| crate::agent::codex_home::from_launch(&env, &info.cwd));
    }
}
