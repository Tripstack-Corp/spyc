//! The screen of the tab a background task was, for the tab it is again: its
//! program doesn't draw it again. It is a snapshot, the tab's own or, for a
//! task taken back, its jar's, and takes in what the task no longer keeps of
//! its output. With it go the process groups that turned kitty keyboard flags
//! on, as any may have crashed and left them on.

use super::BackgroundTasks;
use crate::pane::engine::{Engine, TerminalScreen};
use crate::pane::jar::snapshots::engine_from;
use crate::pane::output_tail::OutputTail;
use crate::pane::pty_host::PtyHost;
use crate::pane::{LeftScreen, PaneEngine};
use spyc_jar::proto::Snapshot;
use std::collections::BTreeMap;

/// The most groups known to have turned the flags on.
const PUSHERS: usize = 16;
/// The longest `CSI > flags u` looked for, all but its last byte.
const PUSH: usize = 16;
/// About how much output the kept screens take in between them in one pass of
/// the loop: their engines run on it, not on a thread as a tab's does.
const A_PASS: usize = 128 * 1024;

/// How much of its output task `id` is to take in one pass, by the `screens`
/// kept: all there is if none is kept for it.
pub(in crate::app) fn in_a_pass(screens: &BTreeMap<u32, KeptScreen>, id: Option<u32>) -> usize {
    if id.is_some_and(|id| screens.contains_key(&id)) {
        A_PASS / screens.len()
    } else {
        usize::MAX
    }
}

pub struct KeptScreen {
    form: Form,
    /// The groups that turned the kitty flags on, the latest last.
    pushers: Vec<u32>,
}

enum Form {
    /// As it was then, till there is output to add.
    Taken(Vec<u8>),
    /// The jar's; the output it gives again starts where this ends.
    Jars(Snapshot),
    Live(Box<PaneEngine>),
}

impl Form {
    /// `None` when the snapshot doesn't decode.
    fn engine(self) -> Option<Box<PaneEngine>> {
        match self {
            Self::Live(engine) => Some(engine),
            Self::Taken(taken) => {
                // The snapshot has its own size.
                let mut engine = Box::new(new_engine(24, 80));
                engine.restore_snapshot(&taken).then_some(engine)
            }
            Self::Jars(kept) => Some(Box::new(engine_from(&kept, (kept.rows, kept.cols)))),
        }
    }
}

fn new_engine(rows: u16, cols: u16) -> PaneEngine {
    // The scrollback budget `Pane::spawn_with_env` uses.
    <PaneEngine as Engine>::new(rows, cols, 10_000)
}

impl KeptScreen {
    /// What `Pane::take_host_and_screen` gave of a tab.
    pub fn of_tab(left: LeftScreen, flags_owner: Option<u32>) -> Self {
        Self {
            form: match left {
                LeftScreen::Taken(taken) => Form::Taken(taken),
                LeftScreen::Live(engine) => Form::Live(engine),
            },
            pushers: flags_owner.into_iter().collect(),
        }
    }

    /// The snapshot a task was taken back with.
    pub const fn of_jar(kept: Snapshot) -> Self {
        Self {
            form: Form::Jars(kept),
            pushers: Vec::new(),
        }
    }

    /// Who turned the flags on that are on now, with `front` in front.
    fn flags_owner(&self, front: Option<u32>) -> Option<u32> {
        let in_front = front.filter(|group| self.pushers.contains(group));
        in_front.or_else(|| self.pushers.last().copied())
    }
}

/// Whether the last `new` bytes of `output` end a sequence that turns kitty
/// keyboard flags on: `CSI > flags u` or `CSI = flags ; mode u`.
fn pushes_flags(output: &[u8], new: usize) -> bool {
    let old = output.len().saturating_sub(new);
    let looked_at = &output[old.saturating_sub(PUSH)..];
    let old = old.min(PUSH);
    looked_at.windows(3).enumerate().any(|(at, start)| {
        let body = &looked_at[at + 3..];
        let digits = body.iter().take(PUSH);
        let len = digits.take_while(|b| b.is_ascii_digit() || **b == b';');
        let len = len.count();
        matches!(start, b"\x1b[>" | b"\x1b[=")
            && body.get(len) == Some(&b'u')
            && at + 3 + len >= old
            && body[..len].iter().any(|b| (b'1'..=b'9').contains(b))
    })
}

/// The program of `host` has printed the last `new` bytes of `output`, and
/// `kept` is the screen of the tab it was: note who turned kitty flags on, and
/// drop what is past the output's cap once that screen has taken it in, so
/// what follows is drawn as it would have been.
pub(in crate::app) fn printed(
    output: &mut OutputTail,
    new: usize,
    host: &PtyHost,
    kept: Option<&mut KeptScreen>,
) {
    if let Some(kept) = kept {
        if pushes_flags(output, new)
            && let Some(group) = host.foreground_pgrp()
        {
            kept.pushers.retain(|known| *known != group);
            if kept.pushers.len() == PUSHERS {
                kept.pushers.remove(0);
            }
            kept.pushers.push(group);
        }
        let past = output.past_cap();
        if !past.is_empty() {
            let form = std::mem::replace(&mut kept.form, Form::Taken(Vec::new()));
            if let Some(mut engine) = form.engine() {
                engine.process(past);
                kept.form = Form::Live(engine);
            }
        }
    }
    output.trim();
}

impl BackgroundTasks {
    /// The screen, `rows` by `cols`, of the tab that task `id` becomes: what
    /// the tab it was showed, then what the task has `printed`, and who turned on
    /// the kitty flags on it with `front` in front, if that is known.
    pub(super) fn screen_for_tab(
        &mut self,
        id: u32,
        printed: &[u8],
        front: Option<u32>,
        (rows, cols): (u16, u16),
    ) -> (PaneEngine, Option<u32>) {
        let kept = self.screens.remove(&id);
        let owner = kept.as_ref().and_then(|kept| kept.flags_owner(front));
        let before = kept.and_then(|kept| kept.form.engine());
        let mut engine = before.map_or_else(|| new_engine(rows, cols), |engine| *engine);
        engine.process(printed);
        // At its old size till here, as its program was.
        if engine.screen().size() != (rows, cols) {
            engine.screen_mut().set_size(rows, cols);
        }
        let owner = owner.filter(|_| engine.modes().get().kitty_flags != 0);
        (engine, owner)
    }
}

#[cfg(test)]
mod tests {
    use super::{KeptScreen, LeftScreen, pushes_flags};

    #[test]
    fn a_push_is_noted_once_with_its_last_byte() {
        for (output, new, pushes) in [
            (&b"\x1b[>1u"[..], 5, true),
            (b"text\x1b[>31uand more", 17, true),
            (b"\x1b[=5;1u", 7, true),
            (b"\x1b[>1u", 1, true),
            (b"\x1b[>1utext", 4, false),
            (b"\x1b[>1", 4, false),
            (b"\x1b[>0u", 5, false),
            (b"\x1b[<u", 4, false),
            (b"\x1b[?u", 4, false),
            (b"\x1b[>4;2m", 7, false),
            (b"", 0, false),
        ] {
            let shown = String::from_utf8_lossy(output);
            assert_eq!(pushes_flags(output, new), pushes, "{shown:?}, {new} new");
        }
    }

    #[test]
    fn the_flags_are_the_front_programs_if_it_asked_else_the_last_that_did() {
        let mut kept = KeptScreen::of_tab(LeftScreen::Taken(Vec::new()), None);
        assert_eq!(kept.flags_owner(Some(1)), None, "nobody asked");
        kept.pushers = vec![1, 2];
        for (front, owner) in [(Some(1), 1), (Some(2), 2), (Some(3), 2), (None, 2)] {
            assert_eq!(kept.flags_owner(front), Some(owner), "{front:?} in front");
        }
    }
}
