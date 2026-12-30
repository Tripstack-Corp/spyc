//! Who in a tab has asked for paste marks: its shell, or a program in front of
//! it. A shell's own asking lets its later pastes in with the marks off
//! ([`super::held_paste`]); an editor's says nothing of the shell that ran it,
//! and macOS's bash, which never asks, would run them, marked or not.
//!
//! The terminal says who is in front, by process group, and a shell gives each
//! job a group of its own. So the groups seen in front make a pile: one not
//! seen before was run by the last one below it that still runs, and one seen
//! before is back, what it ran gone or stopped. An asking is that of the group
//! in front as the output that asks was read. The marks it turned on are off
//! for any other group: a program that is killed, or whose connection is lost,
//! leaves them on. A group that runs under one that asked is let in with it, as
//! a shell turns the marks off for what it runs.
//!
//! An asking with the marks off again may have been another's, a program come
//! and gone before a look. So it says nothing, but in the tab of a shell that is
//! known to ask at each prompt, where it lets in what its group runs, though not
//! the group itself. Something sent to the group with its marks on settles it: a
//! shell reads its next command that way before it runs anything. Output can be
//! read late, with the next program of the line in front already: that one is
//! let in the same way, in such a tab alone. macOS's bash ran a paste that way.
//! It may even have been seen in front before that output came. A shell that
//! asks at each prompt has asked before it runs anything, so while that asking
//! isn't read yet, the first to come is its own, unless what it ran has printed.
//! With no line typed it has run nothing from a prompt: that is a program of its
//! startup files, which asks for itself.
//!
//! A shell that asks does so once for each line it reads. So the lines typed
//! at the tab's own shell with its marks off are counted: until it has asked
//! more often than that, its marks are on for a line typed ahead, about to go
//! off as that one runs, or a job behind a shell that never asks turned them
//! on. That costs a chord where something else read such a line, a question in
//! a startup file. Only a tab that runs a shell here counts so: what is typed
//! at `ssh` first is as likely a password.
//!
//! What can't be told apart: a program in its shell's own group (`$(fzf)`)
//! counts as the shell, `ssh` as all that runs at its far end, and a shell run
//! from one that asked, or from an editor, as let in: macOS's own bash is known
//! by what it is instead ([`super::silent_shell`]).

use super::modes::Asking;

/// The most groups kept: a line of jobs that each take over from the last,
/// with their shell never seen between them, would grow the pile for good.
const DEEPEST: usize = 16;

/// What is known of a group seen in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    group: u32,
    /// It asked, or runs under one that did: its pastes go in, marks or not.
    let_in: bool,
    /// How often marks were asked for with it in front.
    asks: u32,
    /// The lines typed at it with its marks off.
    lines: u32,
    /// How many groups it ran that weren't seen before.
    ran: u32,
    /// It may have printed before what is read next: another has been in front
    /// since, or the pane before this one saw it.
    is_back: bool,
}

impl Seen {
    const fn new(group: u32, let_in: bool) -> Self {
        Self {
            group,
            let_in,
            asks: 0,
            lines: 0,
            ran: 0,
            is_back: false,
        }
    }

    /// Whether it asked for each line it was typed.
    const fn asked_for_each_line(&self) -> bool {
        self.asks > 0 && self.asks >= self.lines
    }
}

/// The groups seen in front that may still be there, the one in front last.
#[derive(Clone, Debug, Default)]
pub(super) struct WhoAsked {
    pile: Vec<Seen>,
    /// The group that asked last: the marks, while they are on, are its.
    marks_of: Option<u32>,
    /// The tab's own program is a shell that runs here.
    a_shell: bool,
    /// And one that asks at each prompt.
    asks_always: bool,
    /// How often that will have asked at the prompt after the lines typed ahead
    /// of it, once one was sent.
    asks_after: Option<u32>,
    /// A line was typed, whoever was in front.
    typed: bool,
}

impl WhoAsked {
    /// Whether the tab's own program is a shell that runs here, and one that asks
    /// at each prompt.
    pub(super) const fn runs_a_shell(&mut self, a_shell: bool, asks_always: bool) {
        self.a_shell = a_shell;
        self.asks_always = asks_always;
    }

    /// The terminal as of now: `front`, if known, is in front, the marks are
    /// on or off (`on`), and `askings` came since the last look. `program`, the
    /// tab's own, was there first. `runs` says whether a group still does.
    pub(super) fn look(
        &mut self,
        (program, front): (Option<u32>, Option<u32>),
        (askings, on): (&[Asking], bool),
        runs: impl Fn(u32) -> bool,
    ) {
        if self.pile.is_empty() {
            self.pile
                .extend(program.map(|group| Seen::new(group, false)));
        }
        let mut came_asking = None;
        for asking in askings {
            let last = self.pile.last().map(|seen| seen.group);
            let Some(group) = asking.group.or(front).or(last) else {
                continue;
            };
            let came =
                self.comes_to(group, &runs) || (asking.at_once && self.the_shells_asking_is_due());
            came_asking = came.then_some(group);
            if let Some(seen) = self.pile.last_mut() {
                seen.asks = seen.asks.saturating_add(asking.times);
            }
            self.marks_of = Some(group);
        }
        if let Some(front) = front {
            self.comes_to(front, &runs);
        }
        self.drop_gone(&runs);
        // Marks come and gone as the group was first seen: the shell's, for a
        // command typed ahead that is in front by now. Below a shell that may
        // never ask they are as likely those of a program that is over.
        if let Some(seen) = self.pile.last_mut()
            && self.asks_always
            && !on
            && came_asking == Some(seen.group)
        {
            seen.let_in = true;
        }
    }

    /// Whether the tab's own program ran what is in front, and an asking of its
    /// own from before that is still to be read, if it asks at each prompt.
    fn the_shells_asking_is_due(&self) -> bool {
        self.typed
            && matches!(&self.pile[..], [own, seen]
                if own.asks < own.ran && seen.asks == 0 && !seen.is_back)
    }

    /// `group` is in front. Whether it wasn't seen before.
    fn comes_to(&mut self, group: u32, runs: &impl Fn(u32) -> bool) -> bool {
        if let Some(at) = self.pile.iter().position(|seen| seen.group == group) {
            self.pile[at].is_back |= at + 1 < self.pile.len();
            self.pile.truncate(at + 1);
            return false;
        }
        self.drop_gone(runs);
        let asked = |below: &Seen| self.asks_always && below.asked_for_each_line();
        let let_in = (self.pile.last()).is_some_and(|below| below.let_in || asked(below));
        if let Some(below) = self.pile.last_mut() {
            below.ran = below.ran.saturating_add(1);
        }
        if self.pile.len() == DEEPEST {
            self.pile.remove(1);
        }
        self.pile.push(Seen::new(group, let_in));
        true
    }

    /// Forget the groups on top that have gone; the tab's program stays.
    fn drop_gone(&mut self, runs: &impl Fn(u32) -> bool) {
        while self.pile.len() > 1 && self.pile.last().is_some_and(|seen| !runs(seen.group)) {
            self.pile.pop();
        }
    }

    /// Whether the group at `at` still has lines to read that were typed ahead
    /// of its prompt.
    fn is_behind(&self, at: usize) -> bool {
        let seen = &self.pile[at];
        self.a_shell && at == 0 && !seen.let_in && seen.asks <= seen.lines
    }

    /// Whether marks that are on were asked for by the group in front.
    pub(super) fn marks_are_its_own(&self) -> bool {
        let front = self.pile.last().map(|seen| seen.group);
        self.marks_of.is_none() || self.marks_of == front
    }

    /// Whether the group in front, the marks being on, is at a prompt of its
    /// own, all that was typed ahead of it read.
    pub(super) fn at_its_prompt(&self) -> bool {
        self.marks_are_its_own()
            && (self.pile.len().checked_sub(1)).is_none_or(|last| !self.is_behind(last))
    }

    /// Whether what is in front was typed ahead at a shell that asked: lines
    /// that wait are for the prompt after it.
    pub(super) fn was_typed_ahead(&self) -> bool {
        self.pile.len() > 1 && self.pile[0].asks > 0 && self.is_behind(0)
    }

    /// Whether the shell `group` waits below what is in front: what it ran has its
    /// place meanwhile. For one not known, over or out of sight, it is the tab's own.
    pub(super) fn is_behind_another(&self, group: Option<u32>) -> bool {
        let at = self.pile.iter().position(|seen| Some(seen.group) == group);
        let at = at.unwrap_or(0);
        let shell = |seen: &Seen| seen.let_in || (self.a_shell && at == 0);
        at + 1 < self.pile.len() && shell(&self.pile[at])
    }

    /// `lines` line ends, or none, are sent to `group`, with the marks on or
    /// off.
    pub(super) fn sent(&mut self, group: Option<u32>, lines: u32, on: bool) {
        self.typed |= lines > 0;
        let (at_prompt, its_marks) = (self.at_its_prompt(), self.marks_are_its_own());
        let Some(seen) = self.pile.last_mut() else {
            return;
        };
        if on && its_marks {
            seen.let_in |= at_prompt && seen.asks > 0 && Some(seen.group) == group;
        } else if group.is_none_or(|group| group == seen.group) {
            seen.lines = seen.lines.saturating_add(lines);
        }
    }

    /// The lines typed at the tab's own shell with its marks off.
    pub(super) fn own_lines(&self) -> u32 {
        self.pile.first().map_or(0, |own| own.lines)
    }

    /// `lines` line ends or `^c` typed as the tab started were sent just now to its
    /// own shell, which has asked: it asks once more for each. Before them it had
    /// `earlier` ([`Self::own_lines`]) to read. One that a job read instead has
    /// no asking of its own, and what waits then waits for the user.
    pub(super) fn sent_lines_ahead(&mut self, lines: u32, earlier: u32) {
        let own = self.pile.first().filter(|own| self.a_shell && own.asks > 0);
        if let Some(own) = own.filter(|_| lines > 0) {
            let at_least = own.asks.max(earlier.saturating_add(1));
            let before = self.asks_after.unwrap_or(0).max(at_least);
            self.asks_after = Some(before.saturating_add(lines));
        }
    }

    /// Whether the tab's own shell is still to read or run one of those lines:
    /// lines that wait are for the prompt after the last.
    pub(super) fn runs_a_line(&self) -> bool {
        let own = self.pile.first();
        self.asks_after
            .is_some_and(|asks| own.is_some_and(|own| own.asks < asks))
    }

    /// Whether the tab's own shell has yet to be at a prompt, so far as is known:
    /// it never asked, and nobody has typed it a line. What is in front is then
    /// its startup files'.
    pub(super) fn shell_still_starts(&self) -> bool {
        self.a_shell && (self.pile.first()).is_none_or(|own| own.asks == 0 && own.lines == 0)
    }

    /// Whether the group in front is let in with the marks off.
    pub(super) fn lets_in(&self) -> bool {
        self.pile.last().is_some_and(|seen| seen.let_in)
    }

    /// Whether it is known who the marks are asked for by.
    pub(super) const fn knows_whose_marks(&self) -> bool {
        self.marks_of.is_some()
    }

    /// Take over what the pane before this one knew of the same program.
    pub(super) fn take_over(&mut self, mut earlier: Self) {
        if let Some(front) = earlier.pile.last_mut() {
            front.is_back = true;
            *self = Self {
                a_shell: self.a_shell,
                asks_always: self.asks_always,
                ..earlier
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::modes::{Modes, SharedModes};
    use super::*;

    /// A look with every group running.
    fn look(who: &mut WhoAsked, front: Option<u32>, asked: bool, on: bool) {
        let asking = Asking {
            group: None,
            times: 1,
            at_once: false,
        };
        let askings = if asked { &[asking][..] } else { &[] };
        who.look((Some(1), front), (askings, on), |_| true);
    }

    /// Jobs that each take over from the last keep the shell at the bottom.
    #[test]
    fn a_long_line_of_jobs_keeps_the_pile_short_and_its_shell() {
        let mut who = WhoAsked::default();
        look(&mut who, Some(1), true, true);
        who.sent(Some(1), 0, true);
        for job in 2..100 {
            look(&mut who, Some(job), false, false);
            assert!(who.lets_in(), "job {job}");
        }
        assert_eq!(who.pile.len(), DEEPEST);
        assert_eq!(who.pile.last().unwrap().group, 99);
        look(&mut who, Some(1), false, false);
        assert_eq!(who.pile.len(), 1);
        assert!(who.lets_in());
    }

    /// A job that others still run under is known when it is back, below more
    /// of them than one.
    #[test]
    fn a_stopped_editor_deep_in_the_pile_is_known_when_it_is_back() {
        let mut who = WhoAsked::default();
        look(&mut who, Some(2), true, true);
        who.sent(Some(2), 0, true);
        for job in 3..6 {
            look(&mut who, Some(job), false, false);
        }
        look(&mut who, Some(2), false, false);
        assert_eq!(who.pile.len(), 2);
        assert!(who.lets_in());
        look(&mut who, Some(1), false, false);
        assert!(!who.lets_in());
    }

    /// The groups nearest the front are the ones kept: one that is back is still
    /// known, and isn't taken for what the program after it ran.
    #[test]
    fn a_long_line_of_jobs_keeps_the_latest() {
        let mut who = WhoAsked::default();
        for job in 2..30 {
            look(&mut who, Some(job), false, false);
        }
        look(&mut who, Some(30), true, true);
        who.sent(Some(30), 0, true);
        look(&mut who, Some(31), false, false);
        assert!(who.lets_in(), "what the one that asked ran");
        look(&mut who, Some(29), false, false);
        assert!(!who.lets_in(), "the one before it, back");
    }

    /// With nobody said to be in front, the one that was still is.
    #[test]
    fn an_asking_with_nobody_known_in_front_is_the_last_ones() {
        let mut who = WhoAsked::default();
        look(&mut who, Some(2), false, false);
        look(&mut who, None, true, true);
        who.sent(Some(2), 0, true);
        assert!(who.lets_in());
        look(&mut who, Some(1), false, false);
        assert!(!who.lets_in());
    }

    /// What is sent to another group than the one that asked settles nothing.
    #[test]
    fn only_what_is_sent_to_the_group_that_asked_settles_it() {
        let mut who = WhoAsked::default();
        look(&mut who, None, true, true);
        for group in [None, Some(2)] {
            who.sent(group, 0, true);
            assert!(!who.lets_in(), "{group:?}");
        }
        who.sent(Some(1), 0, true);
        assert!(who.lets_in());
    }

    /// Marks nobody was seen to ask for: a key typed under them says nothing of
    /// who is in front.
    #[test]
    fn what_is_sent_under_marks_nobody_asked_for_settles_nothing() {
        let mut who = WhoAsked::default();
        look(&mut who, Some(1), false, true);
        who.sent(Some(1), 0, true);
        assert!(!who.lets_in());
    }

    /// A first look with an editor in front, as on a tab taken over from
    /// another spyc, doesn't take the shell for something the editor ran.
    #[test]
    fn a_first_look_past_the_shell_still_has_the_shell_below() {
        let mut who = WhoAsked::default();
        look(&mut who, Some(2), true, true);
        who.sent(Some(2), 0, true);
        assert!(who.lets_in());
        look(&mut who, Some(1), false, false);
        assert!(!who.lets_in());
    }

    /// `vim x; bash`: with the editor gone, what follows it on its line was run
    /// by the shell, though that was never seen between them.
    #[test]
    fn what_follows_a_gone_editor_was_run_by_the_shell() {
        for (editor_runs, let_in) in [(true, true), (false, false)] {
            let mut who = WhoAsked::default();
            look(&mut who, Some(2), true, true);
            who.sent(Some(2), 0, true);
            who.look((Some(1), Some(3)), (&[], false), |g| g != 2 || editor_runs);
            assert_eq!(who.lets_in(), let_in);
        }
    }

    /// A jar that hasn't seen who is in front since names a group that has
    /// gone: the shell is in front, for all that is known.
    #[test]
    fn a_group_that_has_gone_isnt_in_front() {
        let asking = Asking {
            group: Some(2),
            times: 1,
            at_once: false,
        };
        let mut who = WhoAsked::default();
        who.look((Some(1), Some(2)), (&[asking], false), |g| g == 1);
        assert!(!who.lets_in());
        assert_eq!(who.pile.last().unwrap().group, 1);
    }

    /// Each asking goes to the group in front as it was read, not to the one
    /// in front by now.
    #[test]
    fn an_asking_is_the_groups_that_was_in_front() {
        let mut who = WhoAsked::default();
        let asking = Asking {
            group: Some(2),
            times: 1,
            at_once: false,
        };
        who.look((Some(1), Some(3)), (&[asking], false), |g| g != 2);
        assert!(!who.lets_in(), "what the shell ran after it");
    }

    /// What spyc comes to know, in the order it does.
    #[derive(Clone, Copy)]
    enum News {
        /// The jar says that a group is in front.
        Front(u32),
        /// Output, read with that group in front, that blinks the marks or not.
        Output { by: u32, blinks: bool },
    }

    /// Who is let in after `news`, of a zsh typed at, the loop having looked after
    /// each that `looks` has a bit for and at the end; and whether `JOB` was seen
    /// in front before the look that read the marks.
    fn told(news: &[News], looks: u32, far: bool) -> (bool, bool) {
        const JOB: u32 = 2;
        let modes = SharedModes::default();
        let mut who = WhoAsked::default();
        who.runs_a_shell(true, true);
        who.look((Some(1), Some(1)), (&[], false), |_| true);
        who.sent(Some(1), 1, false);
        let (mut front, mut seen_first) = (1, false);
        let looks = looks | 1 << (news.len() - 1);
        for (at, news) in news.iter().enumerate() {
            match *news {
                News::Front(group) => front = group,
                News::Output { by, blinks } => {
                    modes.read_with_in_front(Some(by));
                    if blinks {
                        modes.note_asked();
                    }
                    modes.publish(Modes::default());
                }
            }
            if looks & (1 << at) != 0 {
                let (askings, on) = modes.take_askings();
                if !askings.is_empty() {
                    seen_first = who.pile.iter().any(|seen| seen.group == JOB);
                }
                let runs = |group| !far || group == 1 || group == front;
                who.look((Some(1), Some(front)), (&askings, on), runs);
            }
        }
        (who.lets_in(), seen_first)
    }

    const fn output(by: u32, blinks: bool) -> News {
        News::Output { by, blinks }
    }

    /// A shell that never asks, run by the tab's own and at its prompt, runs a
    /// program that does: read late or in time, and whenever the loop looks, that
    /// lets nothing into the shell once it was seen in front.
    #[test]
    fn what_a_program_ran_lets_nothing_into_it_in_any_order() {
        use News::Front;
        let in_time = [
            Front(2),
            output(2, false),
            Front(3),
            output(3, true),
            Front(2),
            output(2, false),
        ];
        let late = [
            Front(2),
            output(2, false),
            Front(3),
            output(3, false),
            Front(2),
            output(2, true),
        ];
        let mut looked_at = 0;
        for news in [in_time, late] {
            for (looks, far) in (0..1 << 6).flat_map(|looks| [(looks, false), (looks, true)]) {
                let (let_in, seen_first) = told(&news, looks, far);
                looked_at += u32::from(seen_first);
                assert!(!let_in || !seen_first, "looks {looks:06b}, far {far}");
            }
        }
        assert!(looked_at > 64, "premise: {looked_at}");
    }

    /// A command typed ahead at a shell that asks is let in, whether that asking is
    /// read before the command is said to be in front or after, whenever the loop
    /// looks.
    #[test]
    fn a_command_typed_ahead_is_let_in_in_any_order() {
        use News::Front;
        let orders = [
            [
                output(1, false),
                output(1, true),
                Front(2),
                output(2, false),
            ],
            [
                output(1, false),
                Front(2),
                output(2, true),
                output(2, false),
            ],
            [
                output(1, true),
                Front(2),
                output(2, false),
                output(2, false),
            ],
            [
                Front(2),
                output(2, true),
                output(2, false),
                output(2, false),
            ],
        ];
        for news in &orders {
            for (looks, far) in (0..1 << 4).flat_map(|looks| [(looks, false), (looks, true)]) {
                assert!(told(news, looks, far).0, "looks {looks:04b}, far {far}");
            }
        }
    }

    /// An earlier pane that knew nobody leaves what this one has seen.
    #[test]
    fn an_earlier_pane_that_knew_nobody_is_not_taken_over() {
        let mut who = WhoAsked::default();
        look(&mut who, Some(1), true, true);
        who.sent(Some(1), 0, true);
        who.take_over(WhoAsked::default());
        assert!(who.lets_in());
        let mut later = WhoAsked::default();
        later.runs_a_shell(true, false);
        later.take_over(who);
        assert!(later.lets_in() && later.a_shell);
    }
}
