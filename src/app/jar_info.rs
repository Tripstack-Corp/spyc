//! What each tab's jar knows about the tab (`JAR_PROTOCOL.md` R18): that it
//! holds a pane, the tab's id and label, its agent, and its project. A tab
//! demoted to a task keeps its jar, which then holds a task. A spyc that finds
//! a jar no session describes, after a crash, says what it is from these;
//! `spyc --jars` lists jars by them. Each tab's jar is told only what changed,
//! on the loop's pass before it waits, so a rename reaches it however made.
//! That its program is stopped (`suspended`) is told as it is
//! (`jar::Signals::send`), and read back here once a jar is taken back.

use std::collections::HashMap;

use spyc_jar::proto::JarSignal;

use super::App;
use super::tasks::TaskStatus;
use crate::pane::tabs::AsGiven;
use crate::state::sessions::AgentKind;

impl App {
    /// Tell each tab's jar what it holds, where that changed.
    pub(crate) fn settle_jar_info(&mut self) {
        let projects: HashMap<_, _> = self
            .state
            .open_projects()
            .map(|p| (p.id, (p.label(), p.anchor().display().to_string())))
            .collect();
        for (project, tabs) in self.runtime.every_tab_set_mut() {
            let Some((name, home)) = projects.get(&project) else {
                continue;
            };
            for entry in tabs.tabs() {
                let label = entry.info.label.as_given(AsGiven::JarRecord);
                entry.pane.host.tell_jar(&[
                    ("is", "pane"),
                    ("command", &entry.info.command),
                    ("pane_id", &entry.info.id),
                    ("label", label),
                    ("agent", agent_name(entry.info.agent().kind())),
                    ("project", name),
                    ("project_home", home),
                ]);
            }
        }
        // A task keeps the jar it had as a tab, and the tab's other keys.
        for task in &self.runtime.background_tasks.tasks {
            task.host.tell_jar(&[
                ("is", "task"),
                ("command", &task.cmd_display),
                ("label", &task.title),
            ]);
        }
        if let Some(capture) = &self.runtime.pending_capture {
            capture
                .host
                .tell_jar(&capture_info(&capture.cmd_display, &capture.title));
        }
    }
}

impl App {
    /// Show each tab and task taken back as its program was found: stopped
    /// (`^z`, `:pause`) or not. A stop sent as the old connection ended may
    /// have gone nowhere, and is then said to have. A task that `:fg` brought
    /// to the front as it was still taken back, or that couldn't be told to go on
    /// then, is woken once its jar says that it is stopped (#2711). Whether any
    /// changed.
    pub(crate) fn settle_stopped_programs(&mut self) -> bool {
        let mut any = false;
        if let Some(capture) = &mut self.runtime.pending_capture
            && capture.host.found_suspended() == Some(true)
            && let Err(e) = capture.host.signal(JarSignal::Continue)
        {
            any = true;
            self.state.flash_error(format!(
                "the program is suspended, and couldn't be resumed: {e:#}"
            ));
        }
        let mut run = Vec::new();
        for (_, tabs) in self.runtime.every_tab_set_mut() {
            for entry in tabs.tabs_mut() {
                if let Some(stopped) = entry.pane.host.found_suspended()
                    && !entry.pane.is_closed()
                    && entry.info.suspended != stopped
                {
                    entry.info.suspended = stopped;
                    any = true;
                    run.extend((!stopped).then(|| entry.info.shown_label()));
                }
            }
        }
        for task in &mut self.runtime.background_tasks.tasks {
            if let Some(stopped) = task.host.found_suspended()
                && matches!(task.status, TaskStatus::Running)
                && task.paused != stopped
            {
                task.paused = stopped;
                any = true;
                run.extend((!stopped).then(|| format!("task #{}", task.id)));
            }
        }
        if !run.is_empty() {
            let run = run.join(", ");
            self.state
                .flash_error(format!("{run} not stopped: the program still runs"));
        }
        any
    }
}

/// What a `!` capture's jar holds: its start says so (#2230), and the loop
/// tells it the same again.
pub(super) const fn capture_info<'a>(
    command: &'a str,
    label: &'a str,
) -> [(&'static str, &'a str); 3] {
    [("is", "capture"), ("command", command), ("label", label)]
}

/// An agent's name as a saved session spells it.
const fn agent_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Agy => "agy",
        AgentKind::Zot => "zot",
        AgentKind::Other => "other",
    }
}
