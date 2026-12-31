//! A start as it lands: the stand-in it takes the place of, and the tab's
//! state for the pane that does.

use crate::app::session_restore::resumes;
use crate::app::{Pane, project_move};
use crate::pane::jar;
use crate::pane::tabs::TabInfo;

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

/// Have a tab on another host say that its start went into another folder than
/// its own, and be in that one. A start that ran nothing leaves it as it was.
pub(super) fn land_in_its_folder(info: &mut TabInfo, pane: &Pane) {
    if pane.jarred()
        && let Some(far) = info.far.as_mut()
        && let Some(said) = far.lands_in_its_folder()
    {
        info.cwd.clone_from(&far.cwd);
        info.when_started.push((said, true));
    }
}

/// What the session's log says of a tab taken back as `pane`: its program may
/// have ended with no spyc there (#2563).
pub(super) fn taken_back_note(info: &TabInfo, pane: &Pane) -> String {
    let name = info.shown_label();
    if pane.host.ended_away() {
        return format!("{name}: its program had ended when spyc took it back from its jar");
    }
    format!("{name}: taken back from its jar")
}

/// The tab's state, for the pane that took its stand-in's place, `retake` for a
/// tab this spyc had: what to say of the `/resume` it waited for
/// (`session_restore::resumes`).
pub(super) fn settle_landed_tab(
    info: &mut TabInfo,
    pane: &Pane,
    started: bool,
    retake: bool,
) -> Option<String> {
    // A mark was the stand-in's, or the pane's before it.
    info.ended = None;
    if info.launched_agent().kind() == crate::state::sessions::AgentKind::Codex
        && info.codex_home.is_none()
    {
        info.codex_home = pane
            .host
            .launch_environment()
            .and_then(|env| crate::agent::codex_home::from_launch(&env, &info.cwd));
    }
    let said = resumes::settle(info, pane, started, retake);
    info.land_carried_vim(pane.adopted());
    project_move::land_carried_status(info, pane.adopted());
    project_move::land_carried_session(info, pane.adopted());
    said
}
