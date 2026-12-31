//! `^d` or `:detach` met while a program still has input to read, a long paste
//! mostly: the wait for it, in the loop, where the user can stop it. The wait
//! `release_jars` makes (`unread`) comes once the session is saved as let go,
//! its own jar runs and the terminal is given back, so nothing can stop that
//! one. This one comes before `prepare_handover`, with nothing saved, started,
//! told or let go: ending it drops only what it keeps itself, and the paste
//! goes on to its program, which spyc and the tab's jar write as they always do.
//!
//! `Esc` and `^c` stop it, from the list and from the pane, and `^d` in the
//! list changes nothing. Any other key, a paste or a click says that the user is
//! back at work (`at_work`): spyc stays and says so, and what they typed goes
//! where it always goes. Otherwise it ends as the wait at the end does, by the
//! same looks and limits ([`Reads`]), and the `^d` goes on by itself. What a
//! program given up on had not read is then said as the jars are let go, with no
//! second wait for it ([`ReadWait::given_up`]). Input a link to another host lost
//! meanwhile is asked about, as a `^d` just typed would.
//!
//! Neither a jar nor a terminal tells spyc that a program has read, so the
//! loop looks: a deadline ([`Deadline::ReadWait`]) is armed while the wait is on
//! and at no other time. Only a `^d` and a `:detach` wait here. `:upgrade` and
//! `spyc attach -d` have the wait at the end alone.

use std::time::{Duration, Instant};

use super::super::run::RunCtx;
use super::super::scheduler::Deadline;
use super::super::{App, Mode};
use super::Leaving;
use super::unread::{Reading, Reads, SAID_AFTER};
use crate::pane::unread::LOOK_EVERY;

/// How often to look at a program that has input waiting in its terminal. One
/// whose terminal is empty is looked at every [`LOOK_EVERY`], so that the wait
/// ends soon after the last of the input is read.
const UNREAD_LOOK_EVERY: Duration = Duration::from_millis(50);

/// Which detach waits for programs to read, and what came of it.
#[derive(Default)]
pub(in crate::app) struct ReadWait {
    /// The handover asked for last is a `^d`'s or a `:detach`'s, which waits here.
    waits_here: bool,
    /// It has waited here, for all that its question named.
    waited: bool,
    on: Option<On>,
    /// The wait at its limit, for the one at the end to go on from.
    pub(in crate::app) given_up: Option<Reads>,
}

/// A wait under way.
struct On {
    /// Its looks and their limits, from the first look on.
    reads: Option<(Instant, Reads)>,
    /// When it looks again. A pass of the loop that comes sooner, for output or
    /// an agent's call, is no look: so many at once would give a jar no time to
    /// be seen writing on.
    looks_at: Option<Instant>,
    /// How it ended, held back by a question on the screen or an input not yet
    /// taken.
    over: Option<Over>,
    /// The program waited for, by name: the first of them.
    first: String,
    /// Whether the prompt row says so: not for a program that has most likely
    /// read it all already.
    shows: bool,
    /// [`App::never_went_yet`] as it began.
    never_went: usize,
}

/// How a wait ended by itself.
enum Over {
    Read,
    GivenUp(Vec<String>),
}

impl Over {
    /// What came of the wait for `first`, whose tab may have closed, in words.
    fn said(&self, first: &str) -> String {
        match self {
            Self::Read => format!("{first} has no input left to read"),
            Self::GivenUp(left) => {
                let first = left.first().map_or(first, String::as_str);
                format!("{first} hasn't read all its input")
            }
        }
    }
}

impl App {
    const fn read_wait(&mut self) -> &mut ReadWait {
        &mut self.runtime.handover_state.read_wait
    }

    /// A handover is asked for anew, one that `waits_here` or any other: what an
    /// earlier one waited for, or said as it stayed, is no part of it.
    pub(super) fn asks_anew(&mut self, waits_here: bool) {
        let _ = self.ends_read_wait();
        self.says_no_more();
        *self.read_wait() = ReadWait {
            waits_here,
            ..ReadWait::default()
        };
    }

    /// Whether a detach waits for a program to read its input.
    pub(in crate::app) const fn awaits_reads(&self) -> bool {
        self.runtime.handover_state.read_wait.on.is_some()
    }

    /// Whether the detach about to hand over waits first for a program to read
    /// what was sent it, which it then does until it goes on by itself.
    pub(super) fn waits_for_reads(&mut self) -> bool {
        let wait = self.read_wait();
        if !wait.waits_here || std::mem::replace(&mut wait.waited, true) {
            return false;
        }
        let unread = self
            .jar_hosts()
            .find(|(_, host)| host.input_writing() || host.input_outran_terminal());
        let Some((first, _)) = unread else {
            return false;
        };
        // What a wait for a start had begun is this wait's now.
        self.forget_what_ended();
        // What was said before it isn't the wait's.
        self.state.flash = None;
        self.state
            .note_event(&format!("detach: waiting for {first} to read its input"));
        let never_went = self.never_went_yet();
        self.read_wait().given_up = None;
        self.read_wait().on = Some(On {
            reads: None,
            looks_at: None,
            over: None,
            first,
            shows: false,
            never_went,
        });
        true
    }

    /// The `^d` asks again, once a tab has started or for what a link lost: a
    /// yes to that waits here again, where it can be stopped.
    pub(super) const fn waits_anew(&mut self) {
        self.read_wait().waited = false;
    }

    /// How much typed into the tabs waits here for a jar, or was lost with the
    /// link to one.
    fn never_went_yet(&self) -> usize {
        let tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
        tabs.map(|e| e.undelivered_input() + usize::from(e.pane.holds_input()))
            .sum()
    }

    /// Look once whether the programs a `^d` waits for have read their input,
    /// and go on with it once they have or at the wait's limit; arms the next
    /// look while it waits. Whether there is anything to draw.
    pub(in crate::app) fn settle_read_wait(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        ctx.scheduler.disarm(Deadline::ReadWait);
        let Some(mut on) = self.read_wait().on.take() else {
            return false;
        };
        let over = if let Some(over) = on.over.take() {
            over
        } else {
            let (start, reads) = on.reads.get_or_insert_with(|| (now, Reads::new(now)));
            if let Some(at) = on
                .looks_at
                .filter(|at| now < *at && now < reads.given_up_at())
            {
                ctx.scheduler.arm(Deadline::ReadWait, at);
                self.read_wait().on = Some(on);
                return false;
            }
            match reads.look(self.jar_hosts(), now) {
                Reading::All => Over::Read,
                Reading::GivenUp(left) => Over::GivenUp(left),
                Reading::Some { first, holds } => {
                    let shows = on.shows || holds || now >= *start + SAID_AFTER;
                    let drawn = shows && (!on.shows || first != on.first);
                    (on.shows, on.first) = (shows, first);
                    let next = now + if holds { UNREAD_LOOK_EVERY } else { LOOK_EVERY };
                    on.looks_at = Some(next);
                    self.read_wait().on = Some(on);
                    ctx.scheduler.arm(Deadline::ReadWait, next);
                    return drawn;
                }
            }
        };
        // A question is answered first, and an input read and not yet taken may
        // say that the user is at work: either wakes the loop.
        if self.input_waits() || !matches!(self.state.mode, Mode::Normal) {
            on.over = Some(over);
            self.read_wait().on = Some(on);
            return false;
        }
        self.reads_are_over(on, over);
        true
    }

    /// The wait is over by itself: the `^d` goes on, or asks about what a link
    /// lost meanwhile.
    fn reads_are_over(&mut self, on: On, over: Over) {
        if self.never_went_yet() > on.never_went {
            self.withdraw_agreement();
            self.waits_anew();
            self.detach_unless_held_up();
            if self.runtime.handover_state.asked {
                self.begun_by_the_wait(Leaving::Detach, format!("{} has gone", on.first));
            } else if let Mode::Prompting(question) = &mut self.state.mode {
                // It came by itself: a key typed ahead isn't its answer.
                question.hold_until_drawn();
            }
            return;
        }
        if let Over::GivenUp(left) = &over {
            self.read_wait().given_up = on.reads.map(|(_, reads)| reads);
            self.state.note_event(&format!(
                "detach: went on with input unread: {}",
                left.join(", ")
            ));
        }
        self.runtime.handover_state.asked = true;
        self.begun_by_the_wait(Leaving::Detach, over.said(&on.first));
    }

    /// End the wait, spyc staying: what it waited for, when one was on.
    pub(super) fn ends_read_wait(&mut self) -> Option<String> {
        let on = self.read_wait().on.take()?;
        self.withdraw_agreement();
        // One that ended as this came says how.
        let over = on.over.unwrap_or(Over::GivenUp(Vec::new()));
        Some(over.said(&on.first))
    }

    /// The prompt row's line while a `^d` waits for a program to read. How to
    /// stop comes first, where a long name can't push it off.
    pub(super) fn read_wait_notice(&self) -> Option<String> {
        let on = self.runtime.handover_state.read_wait.on.as_ref()?;
        let first = &on.first;
        on.shows
            .then(|| format!("detach (^c stops): waiting for {first} to read its input"))
    }
}
