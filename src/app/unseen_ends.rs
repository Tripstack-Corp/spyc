//! A tab whose terminal closed with its program's end unseen reads
//! `[exited ?]`: the program may have let go of its terminal and run on.
//! Closing the tab ends it (#1936), so each road that closes one asks first,
//! naming the program and saying it is ended: `^a x` and the tab's menu,
//! `:pane-to-task`, which closes a tab whose terminal has closed, `Space x`,
//! and `:q`. A program whose end was seen is asked about by none of them. A tab
//! on another host that shows no program, while its own may run on there, is
//! asked about the same (`remote_tabs`); once its link has dropped, `Space x`
//! and `:q` say that the host was unavailable, as they end only what they can
//! reach.
//!
//! Such a tab looks ended, so the user expects no question: only input read
//! after the frame that first showed the question answers it ([`AnsweredBy`]).
//!
//! So it is with every question a pass of the loop raises from what landed or
//! came due rather than from a key ([`App::hold_raised_question`]): the user
//! was typing something else, or no terminal was there to show it.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossterm::event::{KeyEvent, KeyEventKind};

use super::scheduler::Deadline;
use super::{App, Mode, PaneTabs, Prompt, PromptKind, RunCtx};
use crate::pane::tabs::strip_exit_suffix;

/// How long after its first frame a question a chord was dropped for takes no key: the
/// next key of the chord was on its way.
const AFTER_A_CHORD: Duration = Duration::from_millis(500);

/// How long after a key the same one may be its repeat. The first repeat comes last, after
/// 660 ms at most by the defaults of macOS and Linux.
const NEXT_REPEAT: Duration = Duration::from_millis(700);

/// Which input a question takes for its answer, by how many inputs the reader
/// had sent when a frame first showed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnsweredBy {
    /// Any, typed ahead of it too.
    #[default]
    Any,
    /// None yet: no frame has shown it.
    NoneYet,
    /// The same, and a chord half typed was dropped for it.
    NoneYetForAChord,
    /// None that the reader sends before the loop looks at this time or after
    /// ([`App::settle_question_waits`]). So however late the loop comes to a key, the clock
    /// only leaves it out.
    NoneUntil(Instant),
    /// What the reader sent after this many.
    After(u64),
}

impl AnsweredBy {
    /// A frame that shows the question was written, after which the reader
    /// had sent `inputs_seen`.
    pub(super) fn note_drawn(&mut self, inputs_seen: u64) {
        match self {
            Self::NoneYet => *self = Self::After(inputs_seen),
            Self::NoneYetForAChord => *self = Self::NoneUntil(Instant::now() + AFTER_A_CHORD),
            _ => {}
        }
    }

    /// It is `now`, and the reader has sent `inputs_read`. Until when it still waits.
    fn wait_ends(&mut self, now: Instant, inputs_read: u64) -> Option<Instant> {
        match *self {
            Self::NoneUntil(until) if now < until => Some(until),
            Self::NoneUntil(_) => {
                *self = Self::After(inputs_read);
                None
            }
            _ => None,
        }
    }

    /// Whether the input the loop is taking, its `handled`th, may answer.
    pub(super) const fn takes(self, handled: u64) -> bool {
        match self {
            Self::Any => true,
            Self::NoneYet | Self::NoneYetForAChord | Self::NoneUntil(_) => false,
            Self::After(sent) => handled > sent,
        }
    }
}

/// The last key typed, which may still be held down.
#[derive(Clone, Copy, Debug)]
pub(super) struct LastKey {
    key: KeyEvent,
    /// Which input is no repeat of it.
    anew: AnsweredBy,
    /// Whether it was a repeat itself.
    is_repeat: bool,
}

/// A question that is up, as the loop tells it from another.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum QuestionUp {
    /// `R`'s, by its number (`removals_asked`): it says more once its files
    /// are counted, and still asks about the same ones.
    Removal(u64),
    /// Any other, by its text, which nothing changes while it is up.
    Says(String),
}

/// What closing `tabs` would end unseen, for a question to say: `None` when
/// each program still runs on its terminal or was seen to end.
fn said_of<'a>(tabs: impl Iterator<Item = &'a mut PaneTabs>) -> Option<String> {
    let (mut unseen, mut hosts, mut away) = (Vec::new(), BTreeSet::new(), Vec::new());
    for tab in tabs.flat_map(|t| t.tabs_mut().iter_mut()) {
        let label = strip_exit_suffix(&tab.info.shown_label());
        if let Some(host) = tab.out_of_reach_on() {
            hosts.insert(host.to_string());
            away.push(label);
        } else if tab.pane.outlived_its_terminal() || tab.may_run_unseen_on().is_some() {
            unseen.push(label);
        }
    }
    let said = [ends_unseen(&unseen), out_of_reach(&hosts, &away)];
    let said: Vec<String> = said.into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join("; "))
}

/// The first of `names`, and how many more there are.
fn named(names: &[String]) -> Option<String> {
    let (first, rest) = names.split_first()?;
    Some(match rest.len() {
        0 => format!("'{first}'"),
        more => format!("'{first}' and {more} more"),
    })
}

/// The programs of `tabs` that may still run, which the close ends.
fn ends_unseen(tabs: &[String]) -> Option<String> {
    let them = if tabs.len() == 1 { "it" } else { "them" };
    Some(format!(
        "{} may still run, and this ends {them}",
        named(tabs)?
    ))
}

/// The tabs whose link to one of `hosts` dropped: the close ends only what it
/// can reach.
fn out_of_reach(hosts: &BTreeSet<String>, tabs: &[String]) -> Option<String> {
    let (s, was, has) = if hosts.len() == 1 {
        ("", "was", "has")
    } else {
        ("s", "were", "have")
    };
    let hosts = hosts.iter().map(String::as_str).collect::<Vec<_>>();
    Some(format!(
        "remote host{s} {} {was} unavailable and likely still {has} running jars: {} (ended only \
         if reached)",
        hosts.join(", "),
        named(tabs)?
    ))
}

impl App {
    /// The question up now: noted as the loop's pass begins, before anything
    /// lands.
    pub(super) fn question_up(&self) -> Option<QuestionUp> {
        match &self.state.mode {
            Mode::Prompting(p) if matches!(p.kind, PromptKind::RemoveConfirm) => {
                Some(QuestionUp::Removal(self.state.removals_asked))
            }
            Mode::Prompting(p) => Some(QuestionUp::Says(p.prefix.clone())),
            Mode::Normal => None,
        }
    }

    /// The pass ends. A question that wasn't up as it began (`before`) is
    /// answered once drawn; one a key raised was up, and takes what was typed
    /// ahead.
    pub(super) fn hold_raised_question(&mut self, before: Option<&QuestionUp>) {
        let now = self.question_up();
        if let Mode::Prompting(p) = &mut self.state.mode
            && before != now.as_ref()
        {
            p.hold_until_drawn();
        }
    }

    /// A terminal attached: what is typed there before a frame shows it the
    /// question up now, whoever saw it on the last terminal, answers nothing.
    pub(super) const fn hold_question_for_new_terminal(&mut self) {
        if let Mode::Prompting(p) = &mut self.state.mode {
            p.hold_until_drawn();
        }
        self.runtime.orphan_jars.shown_after = None;
    }

    /// `key` is typed.
    pub(super) fn note_key(&mut self, key: KeyEvent) {
        let handled = self.runtime.inputs_handled;
        let is_repeat = key.kind == KeyEventKind::Repeat
            || self.view.last_key.is_some_and(|last| {
                (last.key.code, last.key.modifiers) == (key.code, key.modifiers)
                    && !last.anew.takes(handled)
            });
        self.view.last_key = Some(LastKey {
            key,
            anew: AnsweredBy::NoneUntil(Instant::now() + NEXT_REPEAT),
            is_repeat,
        });
    }

    /// Whether the key being taken may be a repeat of one held down.
    pub(super) fn key_repeats(&self) -> bool {
        self.view.last_key.is_some_and(|last| last.is_repeat)
    }

    /// Take the keys that a question left out until now, and wake the loop when it may
    /// take the next ones.
    pub(super) fn settle_question_waits(&mut self, now: Instant, ctx: &mut RunCtx) {
        let read = self.runtime.inputs_read.load(Ordering::Acquire);
        let last = self.view.last_key.as_mut();
        let repeats = last.and_then(|last| last.anew.wait_ends(now, read));
        let due = match &mut self.state.mode {
            Mode::Prompting(p) => {
                let chord = p.answered_by.wait_ends(now, read);
                let repeats = repeats.filter(|_| p.kind.takes_no_repeat());
                chord.into_iter().chain(repeats).min()
            }
            Mode::Normal => None,
        };
        match due {
            Some(due) => ctx.scheduler.arm(Deadline::QuestionWait, due),
            None => ctx.scheduler.disarm(Deadline::QuestionWait),
        }
    }

    /// Ask before closing the active tab when its program's end wasn't seen
    /// and it may run: whether it asked.
    pub(super) fn asked_to_end_unseen(&mut self) -> bool {
        let Some(tabs) = self.runtime.project_mut().pane_tabs.as_mut() else {
            return false;
        };
        if !tabs.active_mut().outlived_its_terminal() {
            return false;
        }
        let name = strip_exit_suffix(&self.active_tab_label());
        self.ask_of_active_tab(
            Prompt::simple(
                PromptKind::ClosePane,
                format!("close tab '{name}'? its program may still run, and this ends it [y/N] "),
            )
            .answered_once_drawn(),
        );
        true
    }

    /// What closing the project in view would end unseen.
    pub(super) fn unseen_in_view(&mut self) -> Option<String> {
        said_of(self.runtime.project_mut().pane_tabs.iter_mut())
    }

    /// What quitting would end unseen, in every project.
    pub(super) fn unseen_everywhere(&mut self) -> Option<String> {
        said_of(self.runtime.every_tab_set_mut().map(|(_, tabs)| tabs))
    }
}

#[cfg(test)]
mod tests {
    use super::{AnsweredBy, ends_unseen, out_of_reach};

    #[test]
    fn a_host_out_of_reach_is_named_with_its_tabs_and_near_ones_as_before() {
        let of = |names: &[&str]| -> Vec<String> { names.iter().map(|&n| n.into()).collect() };
        let away = |hosts: &[&str], tabs: &[&str]| {
            out_of_reach(&of(hosts).into_iter().collect(), &of(tabs)).unwrap_or_default()
        };
        assert_eq!(
            away(&["basil"], &["a", "b", "c"]),
            "remote host basil was unavailable and likely still has running jars: 'a' and 2 more \
             (ended only if reached)"
        );
        assert_eq!(
            away(&["mint", "basil"], &["a", "b"]),
            "remote hosts basil, mint were unavailable and likely still have running jars: 'a' and \
             1 more (ended only if reached)"
        );
        assert_eq!(away(&[], &[]), "");
        assert_eq!(ends_unseen(&[]), None);
        assert_eq!(
            ends_unseen(&of(&["a"])).as_deref(),
            Some("'a' may still run, and this ends it")
        );
        assert_eq!(
            ends_unseen(&of(&["a", "b"])).as_deref(),
            Some("'a' and 1 more may still run, and this ends them")
        );
    }

    #[test]
    fn only_input_sent_after_the_first_frame_that_showed_it_answers() {
        let mut by = AnsweredBy::NoneYet;
        assert!(!by.takes(u64::MAX), "undrawn, nothing answers it");
        by.note_drawn(3);
        assert!(!by.takes(3), "read before it was drawn");
        assert!(by.takes(4));
        by.note_drawn(9);
        assert!(by.takes(4), "a later frame changes nothing");
    }

    #[test]
    fn a_question_that_takes_any_input_keeps_taking_it() {
        let mut by = AnsweredBy::Any;
        by.note_drawn(3);
        assert!(by.takes(1));
    }
}
