//! A tab whose terminal closed with its program's end unseen
//! (`TabEnd::Unseen`) says that it may still run: the program may have let go
//! of its terminal and run on.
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
use std::time::Instant;

use crossterm::event::KeyEvent;

use super::file_ops::still::{OnceStill, TypedKey};
use super::scheduler::Deadline;
use super::{App, Mode, PaneTabs, Prompt, PromptKind, RunCtx};
use crate::keymap::{Resolver, UserKeymap};

/// Which input a question takes for its answer, by how many inputs the reader
/// had sent when a frame first showed it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AnsweredBy {
    /// Any, typed ahead of it too.
    #[default]
    Any,
    /// None yet: no frame has shown it.
    NoneYet,
    /// What the reader sent after this many.
    After(u64),
    /// A no at any time, and a yes from hands that were still: it replaces files.
    OnceStill(Box<OnceStill>),
}

impl AnsweredBy {
    /// For a question that `chord`, half typed in the list, was dropped for.
    pub(super) fn once_still(chord: Resolver) -> Self {
        Self::OnceStill(Box::new(OnceStill::undrawn(chord)))
    }

    /// A frame that shows the question was written, after which the reader
    /// had sent `inputs_seen`.
    pub(super) fn note_drawn(&mut self, inputs_seen: u64) {
        match self {
            Self::NoneYet => *self = Self::After(inputs_seen),
            Self::OnceStill(still) => still.note_drawn(Instant::now()),
            Self::Any | Self::After(_) => {}
        }
    }

    /// The question is to be drawn, or drawn again, before it is answered.
    pub(super) fn hold_until_drawn(&mut self) {
        match self {
            Self::OnceStill(still) => still.hold_until_drawn(),
            _ => *self = Self::NoneYet,
        }
    }

    /// Whether `key`, the loop's `handled`th input, may answer. `before` is the key typed
    /// before it.
    pub(super) fn takes(
        &self,
        key: &KeyEvent,
        handled: u64,
        before: Option<TypedKey>,
        keymap: &UserKeymap,
    ) -> bool {
        match self {
            Self::OnceStill(still) => still.takes(key, handled, before, keymap),
            _ => self.takes_input(handled),
        }
    }

    /// The same of an input that may be a paste, which never answers one that replaces files.
    pub(super) const fn takes_input(&self, handled: u64) -> bool {
        match self {
            Self::Any => true,
            Self::NoneYet | Self::OnceStill(_) => false,
            Self::After(sent) => handled > *sent,
        }
    }

    /// Whether it takes the keys from a program in front of the list: one that
    /// replaces files does only from hands that were still, so that a key meant
    /// for the program isn't even a no.
    pub(super) fn takes_over_another(&self, handled: u64, before: Option<TypedKey>) -> bool {
        match self {
            Self::OnceStill(still) => still.were_still(handled, before),
            _ => self.takes_input(handled),
        }
    }
}

/// A question that is up, as the loop tells it from another.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum QuestionUp {
    /// `R`'s, by its number (`removals_asked`): it says more once its files
    /// are counted, and still asks about the same ones.
    Removal(u64),
    /// Any other, by its text: one about leaving that is put anew
    /// (`App::settle_leave_question`) is another question.
    Says(String),
}

/// What closing `tabs` would end unseen, for a question to say: `None` when
/// each program still runs on its terminal or was seen to end.
fn said_of<'a>(tabs: impl Iterator<Item = &'a mut PaneTabs>) -> Option<String> {
    let (mut unseen, mut hosts, mut away) = (Vec::new(), BTreeSet::new(), Vec::new());
    for tab in tabs.flat_map(|t| t.tabs_mut().iter_mut()) {
        let label = tab.info.shown_label();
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
        if let Some(ask) = self.state.removal_up() {
            return Some(QuestionUp::Removal(ask));
        }
        match &self.state.mode {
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
    pub(super) fn hold_question_for_new_terminal(&mut self) {
        if let Mode::Prompting(p) = &mut self.state.mode {
            p.hold_until_drawn();
        }
        self.runtime.orphan_jars.shown_after = None;
    }

    /// A frame was written to the terminal, after which the reader had sent
    /// `inputs_seen`. A question that waits to be drawn, or a pop-up about jars
    /// no spyc owns (`orphan_jars`), is answered only by input sent after the
    /// first frame that showed it. A frame below the size floor shows none, nor
    /// does one with a pager over the question, nor the full-screen image, drawn
    /// over everything.
    pub(super) fn note_frame_drawn(&mut self, inputs_seen: u64) {
        if self.frame_too_small() || self.view.image_view.is_some() {
            return;
        }
        self.note_failure_drawn(inputs_seen);
        if self.a_pager_hides_the_question() {
            return;
        }
        let Mode::Prompting(p) = &mut self.state.mode else {
            return;
        };
        p.answered_by.note_drawn(inputs_seen);
        if matches!(
            p.kind,
            PromptKind::OrphanJars { .. } | PromptKind::OrphanJarsDiscard { .. }
        ) {
            let shown_after = &mut self.runtime.orphan_jars.shown_after;
            shown_after.get_or_insert(inputs_seen);
        }
    }

    /// Whether a pager in front may cover the prompt row and its question: a `!`
    /// command's doesn't (`render_modal_pager`), nor any a question's pop-up.
    fn a_pager_hides_the_question(&self) -> bool {
        let pager = self.view.project().pager.as_ref();
        let popup = matches!(&self.state.mode, Mode::Prompting(p) if p.kind.draws_as_popup());
        pager.is_some_and(|view| matches!(view.mount, crate::ui::pager::Mount::Overlay))
            && !popup
            && !self.capture_is_in_front()
    }

    /// Let the question that replaces files take what is typed from now on, if the user's
    /// hands were still. Otherwise wake the loop when they may have been.
    pub(super) fn settle_question_waits(&mut self, now: Instant, ctx: &mut RunCtx) {
        let read = self.runtime.inputs_read.load(Ordering::Acquire);
        let last = self.view.last_keys.last;
        let due = match &mut self.state.mode {
            Mode::Prompting(Prompt {
                answered_by: AnsweredBy::OnceStill(still),
                ..
            }) => still.wait_ends(now, read, last),
            _ => None,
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
        let name = self.active_tab_label();
        self.ask_of_active_tab(
            Prompt::simple(
                PromptKind::ClosePane,
                format!("close tab '{name}'? This ends its program if it still runs [y/N] "),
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

    /// The tabs that run with no jar on this machine, on a host or outside a jar:
    /// `spyc shutdown` lists tabs by their jars here, and `:q` only counts these.
    pub(super) fn running_without_a_jar_here(&mut self) -> Vec<String> {
        (self.runtime.every_tab_set_mut())
            .flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut())
            .filter(|tab| tab.info.far.is_some() || !tab.pane.jarred())
            .filter_map(|tab| {
                let runs = !tab.pane.is_closed() && tab.out_of_reach_on().is_none();
                let label = tab.info.shown_label();
                runs.then(|| format!("the tab {label} is running, and this ends it"))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{AnsweredBy, ends_unseen, out_of_reach};
    use crossterm::event::KeyCode;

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
        assert!(!takes(&by, u64::MAX), "undrawn, nothing answers it");
        by.note_drawn(3);
        assert!(!takes(&by, 3), "read before it was drawn");
        assert!(takes(&by, 4));
        by.note_drawn(9);
        assert!(takes(&by, 4), "a later frame changes nothing");
    }

    #[test]
    fn a_question_that_takes_any_input_keeps_taking_it() {
        let mut by = AnsweredBy::Any;
        by.note_drawn(3);
        assert!(takes(&by, 1));
    }

    fn takes(by: &AnsweredBy, handled: u64) -> bool {
        let keymap = crate::keymap::UserKeymap::default();
        by.takes(&KeyCode::Char('x').into(), handled, None, &keymap)
    }
}
