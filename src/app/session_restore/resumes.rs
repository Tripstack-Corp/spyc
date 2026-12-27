//! A Claude's `/resume` (`pane::tabs::resume`) when its tab gets another pane
//! before it was typed and checked. A pane that takes the tab's jar back goes
//! on with it; a background task is typed nothing and keeps it until it is a
//! tab again. What a handover leaves nobody types, so it is said.

use super::super::{App, RESTORE_BANNER_SETTLE, RESTORE_RESUME_ENTER_DELAY};
use super::super::{RESTORE_RESUME_VERIFY_DELAY, RESTORE_RESUME_VERIFY_TAIL};
use crate::pane::Pane;
use crate::pane::tabs::{PendingResumeSend, TabInfo, resume_still_unsubmitted};
use std::path::PathBuf;
use std::time::Instant;

/// What a background task keeps of the agent's tab it was: its conversation,
/// where that is kept, and the `/resume` still to be typed.
pub struct Kept {
    sid: String,
    cwd: PathBuf,
    claude_home: Option<PathBuf>,
    send: Option<PendingResumeSend>,
}

impl Kept {
    /// Whether it still waits for its `/resume`.
    pub const fn waits(&self) -> bool {
        self.send.is_some()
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

/// What the task that the tab `info`, shown by `pane`, becomes keeps of it: no
/// line to type that Claude has taken.
pub(in crate::app) fn kept(info: &mut TabInfo, pane: &Pane) -> Option<Kept> {
    let send = info.pending_resume_send.take().filter(|send| {
        !matches!(send, PendingResumeSend::Verify { sid, .. }
            if !resume_still_unsubmitted(&pane.recent_lines(RESTORE_RESUME_VERIFY_TAIL), sid))
    });
    let sid = send.as_ref().map(|send| send.sid().to_string());
    Some(Kept {
        sid: sid.or_else(|| info.live_session_id.take())?,
        cwd: info.cwd.clone(),
        claude_home: info.claude_home.clone(),
        send,
    })
}

/// That nothing types `send` into `what` any more, and what to do.
fn untyped(what: &str, send: &PendingResumeSend) -> String {
    let sid = send.sid();
    format!("{what} isn't back in its conversation: type /resume {sid} there")
}

impl App {
    /// Give the tab `info`, made of the task `id`, what the task kept for it:
    /// what the user may have to do about it. The new pane shows nothing from
    /// before, so whether a line typed then still waits can't be told.
    pub(in crate::app) fn give_kept_resume(&mut self, id: u32, info: &mut TabInfo) -> &'static str {
        let Some(kept) = self.runtime.background_tasks.resumes.remove(&id) else {
            return "";
        };
        info.live_session_id = Some(kept.sid);
        info.cwd = kept.cwd;
        info.claude_home = kept.claude_home;
        info.pending_resume_send = kept.send.map(again);
        match &info.pending_resume_send {
            Some(PendingResumeSend::Verify { .. }) => "; press Enter if its /resume still waits",
            _ => "",
        }
    }

    /// Each Claude a handover leaves without the `/resume` it waits for: a
    /// task's or the capture's, and a tab's still restarting or being taken
    /// back.
    pub(in crate::app) fn resumes_left(&self) -> Vec<String> {
        let runtime = &self.runtime;
        let tabs = (runtime.every_tab_set())
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|e| e.pane.stands_in_for_ours())
            .filter_map(|e| {
                let send = e.info.pending_resume_send.as_ref()?;
                Some(untyped(&format!("tab {}", e.info.shown_label()), send))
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
