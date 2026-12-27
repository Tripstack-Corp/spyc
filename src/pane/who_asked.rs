//! Who in a tab has asked for paste marks: its shell, or a program in front of
//! it. A shell's own asking lets its later pastes in with the marks off
//! ([`super::held_paste`]); an editor's says nothing of the shell that ran it,
//! and macOS's bash, which never asks, would run them.
//!
//! The terminal says who is in front, by process group, and a shell gives each
//! job a group of its own. So the groups seen in front make a pile: one not
//! seen before was run by the one that was there, and one seen before is back,
//! what it ran gone or stopped. An asking is the group's in front. A group
//! that runs under one that asked is let in with it, as a shell turns the
//! marks off for what it runs.
//!
//! An asking seen only once it is over may have been another's, a program come
//! and gone between two looks, so it lets in what its group runs but not the
//! group itself. Something sent to the group with its marks on settles it:
//! a shell reads its next command that way before it runs anything.
//!
//! What can't be told apart: a program in its shell's own group (`$(fzf)`)
//! counts as the shell, `ssh` as all that runs at its far end, and a shell run
//! from one that asked, or from an editor, as let in.

/// What is known of a group's asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    No,
    /// It, or a program it ran that was gone before a look.
    Perhaps,
    /// It, or the one that ran it.
    Yes,
}

/// The most groups kept: a line of jobs that each take over from the last,
/// with their shell never seen between them, would grow the pile for good.
const DEEPEST: usize = 16;

/// The groups seen in front that may still be there, the one in front last.
#[derive(Clone, Debug, Default)]
pub(super) struct WhoAsked {
    pile: Vec<(u32, Asked)>,
}

impl WhoAsked {
    /// The terminal as of now: `front`, if known, is in front, marks asked for
    /// since the last look or not (`asked`), and on or off (`on`). `program`,
    /// the tab's own, was there first. Whether there was a group to go by.
    pub(super) fn look(
        &mut self,
        program: Option<u32>,
        front: Option<u32>,
        asked: bool,
        on: bool,
    ) -> bool {
        if self.pile.is_empty() {
            self.pile.extend(program.map(|group| (group, Asked::No)));
        }
        let Some(group) = front.or_else(|| self.pile.last().map(|(group, _)| *group)) else {
            return false;
        };
        // Asked for and turned off again as `group` came to the front: by the
        // group it took over from as likely as by itself.
        if asked && !on {
            self.perhaps();
        }
        if let Some(at) = self.pile.iter().position(|(seen, _)| *seen == group) {
            self.pile.truncate(at + 1);
        } else {
            let runs_under_one = self.in_front().is_some_and(|by| by >= Asked::Perhaps);
            let known = if runs_under_one {
                Asked::Yes
            } else {
                Asked::No
            };
            if self.pile.len() == DEEPEST {
                self.pile.remove(1);
            }
            self.pile.push((group, known));
        }
        if asked {
            self.perhaps();
        }
        true
    }

    fn in_front(&self) -> Option<Asked> {
        self.pile.last().map(|(_, asked)| *asked)
    }

    fn perhaps(&mut self) {
        if let Some((_, asked)) = self.pile.last_mut() {
            *asked = (*asked).max(Asked::Perhaps);
        }
    }

    /// Whether something sent to the group in front would settle its asking.
    pub(super) fn unsettled(&self) -> bool {
        self.in_front() == Some(Asked::Perhaps)
    }

    /// Something is sent with the marks on, `group` in front.
    pub(super) fn sent_with_marks_on(&mut self, group: Option<u32>) {
        if let Some((in_front, asked)) = self.pile.last_mut()
            && *asked == Asked::Perhaps
            && Some(*in_front) == group
        {
            *asked = Asked::Yes;
        }
    }

    /// Whether the group in front is let in with the marks off.
    pub(super) fn lets_in(&self) -> bool {
        self.in_front() == Some(Asked::Yes)
    }

    /// Take over what the pane before this one knew of the same program.
    pub(super) fn take_over(&mut self, earlier: Self) {
        if !earlier.pile.is_empty() {
            *self = earlier;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Jobs that each take over from the last keep the shell at the bottom.
    #[test]
    fn a_long_line_of_jobs_keeps_the_pile_short_and_its_shell() {
        let mut who = WhoAsked::default();
        who.look(Some(1), Some(1), true, true);
        who.sent_with_marks_on(Some(1));
        for job in 2..100 {
            who.look(Some(1), Some(job), false, false);
            assert!(who.lets_in(), "job {job}");
        }
        assert_eq!(who.pile.len(), DEEPEST);
        who.look(Some(1), Some(1), false, false);
        assert_eq!(who.pile, [(1, Asked::Yes)]);
    }

    /// What is sent to another group than the one that asked settles nothing.
    #[test]
    fn only_what_is_sent_to_the_group_that_asked_settles_it() {
        let mut who = WhoAsked::default();
        who.look(Some(1), None, true, true);
        for group in [None, Some(2)] {
            who.sent_with_marks_on(group);
            assert!(who.unsettled() && !who.lets_in(), "{group:?}");
        }
        who.sent_with_marks_on(Some(1));
        assert!(who.lets_in());
    }

    /// Marks left on by a program that is gone are nobody's: a key typed under
    /// them says nothing of who is in front.
    #[test]
    fn what_is_sent_under_marks_nobody_asked_for_settles_nothing() {
        let mut who = WhoAsked::default();
        who.look(Some(1), Some(1), false, true);
        who.sent_with_marks_on(Some(1));
        assert!(!who.lets_in());
    }

    /// A first look with an editor in front, as on a tab taken over from
    /// another spyc, doesn't take the shell for something the editor ran.
    #[test]
    fn a_first_look_past_the_shell_still_has_the_shell_below() {
        let mut who = WhoAsked::default();
        assert!(!who.look(None, None, true, true), "nobody to go by");
        assert!(who.look(Some(1), Some(2), true, true));
        who.sent_with_marks_on(Some(2));
        assert!(who.lets_in());
        who.look(Some(1), Some(1), false, false);
        assert!(!who.lets_in());
    }
}
