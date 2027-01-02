//! A Claude's `/resume` (`pane::tabs::resume`) when its tab gets another pane
//! before it was typed and checked. A pane that takes the tab's jar back goes
//! on with it; a background task is typed nothing and keeps it until it is a
//! tab again. What a handover leaves nobody types, so it is said.

use super::super::{App, RESTORE_BANNER_SETTLE, RESTORE_RESUME_ENTER_DELAY};
use super::super::{RESTORE_RESUME_VERIFY_DELAY, RESTORE_RESUME_VERIFY_TAIL};
use crate::pane::Pane;
use crate::pane::tabs::{PendingResumeSend, TabInfo, resume_still_unsubmitted};
use crate::state::sessions::SavedTab;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// What a background task keeps of the tab it was, beside what its agent said
/// and is known by (`tasks/was_tab.rs`): its directory, its agent's conversation, and the
/// `/resume` still to be typed.
pub struct Kept {
    cwd: PathBuf,
    conversation: Option<Conversation>,
    /// A codex's conversation, and the home its files are in.
    codex: (Option<String>, Option<PathBuf>),
    send: Option<PendingResumeSend>,
}

/// An agent's conversation, and where that is kept.
struct Conversation {
    sid: String,
    claude_home: Option<PathBuf>,
}

impl Kept {
    /// Whether it still waits for its `/resume`.
    pub const fn waits(&self) -> bool {
        self.send.is_some()
    }

    /// What the user may have to do once it is a tab again: its screen from
    /// before can't always be shown, so whether a line typed then still waits
    /// can't always be told.
    pub const fn to_do(&self) -> &'static str {
        match &self.send {
            Some(PendingResumeSend::Verify { .. }) => "; press Enter if its /resume still waits",
            _ => "",
        }
    }

    /// Give it to the tab `info`, made of that task.
    pub fn give(self, info: &mut TabInfo) {
        info.cwd = self.cwd;
        (info.codex_session_id, info.codex_home) = self.codex;
        if let Some(conversation) = self.conversation {
            info.live_session_id = Some(conversation.sid);
            info.claude_home = conversation.claude_home;
        }
        info.pending_resume_send = self.send.map(again);
    }
}

/// `send`, for a new pane of the program it was for: each wait starts again, as
/// a pane draws what the program shows only after a moment.
fn again(send: PendingResumeSend) -> PendingResumeSend {
    use PendingResumeSend::{Enter, Text, Verify};
    let now = Instant::now();
    match send {
        Text { sid, .. } => Text {
            sid,
            after: now + RESTORE_BANNER_SETTLE,
        },
        Enter { sid, .. } => Enter {
            sid,
            after: now + RESTORE_RESUME_ENTER_DELAY,
        },
        Verify {
            sid, retries_left, ..
        } => Verify {
            sid,
            after: now + RESTORE_RESUME_VERIFY_DELAY,
            retries_left,
        },
    }
}

/// What the tab `info` is still to be typed, once `pane` has taken its
/// stand-in's place: a program started now, or one this spyc had and took back
/// (`retake`), gets its `/resume`; one another spyc left is in its
/// conversation. What to say when it can't be typed any more.
pub(in crate::app) fn settle(
    info: &mut TabInfo,
    pane: &Pane,
    started: bool,
    retake: bool,
) -> Option<String> {
    let send = info.pending_resume_send.take()?;
    if started && !pane.detached() && pane.adopted() == retake {
        info.pending_resume_send = Some(again(send));
        return None;
    }
    (retake && pane.detached()).then(|| untyped(&format!("tab {}", info.shown_label()), &send))
}

/// The conversation that the tab of `saved` is saved in, when `pane` has taken its
/// claude back from its jar and that claude, by its own record, is in another one
/// with nothing said in it yet: the spyc that restarted it ended before it typed
/// the `/resume`. A claude with no record, or one that spyc can't read, isn't
/// known to be. `own_home` is spyc's own Claude home. Reads the disk: on a start's
/// worker.
pub(in crate::app) fn taken_back_outside(
    saved: &SavedTab,
    pane: &Pane,
    own_home: Option<&Path>,
) -> Option<String> {
    use crate::state::sessions::{AgentKind, running_claude_session};
    if !pane.adopted() || saved.effective_kind() != AgentKind::Claude {
        return None;
    }
    let sid = saved.agent_session_id.as_ref()?;
    let home = saved.claude_home.as_deref().or(own_home)?;
    let program = pane.host.jar_facts().program()?;
    let now = running_claude_session(home, program.pid, program.started)?;
    is_outside(home, sid, &now).then(|| sid.clone())
}

/// Whether a claude in the conversation `now` has nothing there and something to go
/// back to in `saved`: with no transcript of that one, `/resume` would find none.
fn is_outside(home: &Path, saved: &str, now: &str) -> bool {
    now != saved && !has_a_transcript(home, now) && has_a_transcript(home, saved)
}

/// Whether the conversation `sid` has a transcript under `home`, whichever folder
/// its claude keeps it for.
fn has_a_transcript(home: &Path, sid: &str) -> bool {
    crate::reads_here::reading();
    let kept_for = std::fs::read_dir(home.join("projects"));
    (kept_for.into_iter().flatten().flatten())
        .any(|folder| folder.path().join(format!("{sid}.jsonl")).exists())
}

/// What to say of a tab [`taken_back_outside`] its conversation `sid`. It is said,
/// not typed: a line may wait in its prompt, or its user may have cleared it.
pub(in crate::app) fn outside(info: &TabInfo, sid: &str) -> String {
    let tab = info.shown_label();
    format!("tab {tab} isn't in the conversation it was saved in: type /resume {sid} there")
}

/// What the task that the tab `info`, shown by `pane`, becomes keeps of it: no
/// line to type that Claude has taken.
pub(in crate::app) fn kept(info: &mut TabInfo, pane: &Pane) -> Kept {
    let send = info.pending_resume_send.take().filter(|send| {
        !matches!(send, PendingResumeSend::Verify { sid, .. }
            if !resume_still_unsubmitted(&pane.recent_lines(RESTORE_RESUME_VERIFY_TAIL), sid))
    });
    let sid = send.as_ref().map(|send| send.sid().to_string());
    let sid = sid.or_else(|| info.live_session_id.take());
    Kept {
        cwd: info.cwd.clone(),
        codex: (info.codex_session_id.take(), info.codex_home.clone()),
        conversation: sid.map(|sid| Conversation {
            sid,
            claude_home: info.claude_home.clone(),
        }),
        send,
    }
}

/// That nothing types `send` into `what` any more, and what to do.
fn untyped(what: &str, send: &PendingResumeSend) -> String {
    let sid = send.sid();
    format!("{what} didn't resume its conversation: type /resume {sid} there")
}

/// That `what` may start with `send` never typed into it, and what to do then.
fn maybe_untyped(what: &str, send: &PendingResumeSend) -> String {
    let sid = send.sid();
    format!("{what} may not resume its conversation: if so, type /resume {sid} there")
}

impl App {
    /// Each Claude a handover leaves without the `/resume` it waits for: a
    /// task's or the capture's, and a tab's still restarting or being taken
    /// back. A restored tab's may run in its conversation, or start again in
    /// none before spyc has gone, so that is said as an "if".
    pub(in crate::app) fn resumes_left(&self) -> Vec<String> {
        let runtime = &self.runtime;
        let tabs = (runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| e.pane.starting() && e.info.far.is_none())
            .filter_map(|e| {
                let send = e.info.pending_resume_send.as_ref()?;
                let what = format!("tab {}", e.info.shown_label());
                Some(if e.pane.stands_in_for_ours() {
                    untyped(&what, send)
                } else {
                    maybe_untyped(&what, send)
                })
            });
        let tasks = (runtime.background_tasks.tasks.iter())
            .filter(|t| matches!(t.status, super::super::tasks::TaskStatus::Running))
            .map(|t| t.id);
        let capture = (runtime.pending_capture.iter())
            .filter(|c| !c.finished)
            .filter_map(|c| c.original_id);
        let kept = tasks.chain(capture).filter_map(|id| {
            let send = runtime.background_tasks.resumes.get(&id)?.send.as_ref()?;
            Some(untyped(&format!("task #{id}"), send))
        });
        tabs.chain(kept).collect()
    }

    /// Say [`Self::resumes_left`] on the terminal and in the event log, which
    /// the next spyc shows.
    pub(in crate::app) fn say_resumes_left(&mut self) {
        let left = self.resumes_left();
        if left.is_empty() {
            return;
        }
        for said in left {
            crate::stderr_capture::say(format_args!("spyc: {said}"));
            self.state.note_event(&said);
        }
        self.flush_events();
    }
}

#[cfg(test)]
mod tests {
    use super::is_outside;

    /// A claude is said to be outside its saved conversation only where that one has
    /// something to go back to and the one it is in has nothing.
    #[test]
    fn a_claude_is_outside_only_a_conversation_it_can_go_back_to() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("projects/one");
        std::fs::create_dir_all(&folder).unwrap();
        for spoken in ["saved", "other"] {
            std::fs::write(folder.join(format!("{spoken}.jsonl")), "").unwrap();
        }
        for (saved, now, outside) in [
            ("saved", "new", true),
            ("saved", "saved", false),
            ("saved", "other", false),
            ("never-spoken", "new", false),
        ] {
            assert_eq!(
                is_outside(home.path(), saved, now),
                outside,
                "{saved} {now}"
            );
        }
    }
}
