//! A Claude's `/resume` (`pane::tabs::resume`) when its tab gets another pane
//! before it was typed and checked: a pane that takes the tab's jar back goes on
//! with it.

use super::super::{
    RESTORE_BANNER_SETTLE, RESTORE_RESUME_ENTER_DELAY, RESTORE_RESUME_VERIFY_DELAY,
};
use crate::pane::Pane;
use crate::pane::tabs::{PendingResumeSend, TabInfo};
use std::time::Instant;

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

/// That nothing types `send` into `what` any more, and what to do.
fn untyped(what: &str, send: &PendingResumeSend) -> String {
    let sid = send.sid();
    format!("{what} isn't back in its conversation: type /resume {sid} there")
}
