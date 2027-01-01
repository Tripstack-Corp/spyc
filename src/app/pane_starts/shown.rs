//! What the tab in view shows while its program starts or is taken back
//! (#2874): the steps its worker says it is at (`pane::jar::steps`), those of
//! the connection to its host, and how each goes, as `ui::start_steps` draws
//! them.
//!
//! [`App::settle_start_steps`] looks before each frame and wakes the loop for
//! the next: ten times a second while something is asked and answers, once a
//! second where only seconds change, and not at all where the start waits for
//! the user. A start under [`GRACE`] shows none of it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::App;
use super::super::run::RunCtx;
use super::super::scheduler::Deadline;
use crate::pane::jar::steps::{Look, State, Step, Steps};
use crate::remote::Busy;
use crate::remote::ssh::hosts;
use crate::ui::start_steps::{Bar, Mark, Row, StartSteps};

/// How long a start has before its tab shows its steps.
const GRACE: Duration = Duration::from_millis(500);
/// How long each frame shows while something moves.
const FRAME: Duration = Duration::from_millis(100);
/// How long with no answer before the tab says so and nothing on it moves.
const QUIET: Duration = Duration::from_secs(5);

/// What a start waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waits {
    /// An answer to what it asks.
    Answer,
    /// The time of its next try.
    Until(Instant),
    /// The user.
    User,
}

/// A start as it stands at one moment.
struct Start {
    began: Instant,
    said: String,
    look: Look,
    waits: Waits,
    keys: String,
}

impl Start {
    /// What the tab shows of it at `now`, and when that next changes by
    /// itself.
    fn at(self, now: Instant) -> (Option<StartSteps>, Option<Instant>) {
        let shown = self.began + GRACE;
        let Some(since) = now.checked_duration_since(shown) else {
            return (None, Some(shown));
        };
        let Look {
            steps, answered, ..
        } = &self.look;
        let sending = (steps.iter().rev()).find(|step| step.runs() && step.sent.is_some());
        // What has begun since the last answer has had no time to answer yet.
        let began = steps
            .iter()
            .filter(|step| step.runs())
            .map(|step| step.began);
        let heard = began.chain(*answered).max().unwrap_or(self.began);
        let quiet = now.saturating_duration_since(heard);
        let bar = match (self.waits, sending.and_then(|step| step.sent)) {
            (Waits::Until(_) | Waits::User, _) => Bar::None,
            (Waits::Answer, _) if quiet >= QUIET => Bar::Still,
            (Waits::Answer, Some((sent, size))) => Bar::Sent(sent as f64 / size.max(1) as f64),
            (Waits::Answer, None) => Bar::Moves,
        };
        let moves = matches!(bar, Bar::Sent(_) | Bar::Moves);
        let frame = if moves {
            u64::try_from(since.as_millis() / FRAME.as_millis()).unwrap_or(u64::MAX)
        } else {
            0
        };
        let next = match self.waits {
            Waits::User => None,
            _ if moves => Some(shown + FRAME * u32::try_from(frame + 1).unwrap_or(u32::MAX)),
            // The next whole second of the start, by which its times are said.
            _ => Some(self.began + Duration::from_secs((now - self.began).as_secs() + 1)),
        };
        let start = StartSteps {
            frame,
            going: self.going(now, quiet),
            steps: steps.iter().map(|step| row(step, now)).collect(),
            said: self.said,
            bar,
            keys: self.keys,
        };
        (Some(start), next)
    }

    /// How it goes, in words: the bytes sent, then when the last answer came.
    fn going(&self, now: Instant, quiet: Duration) -> String {
        let sent = self.look.steps.iter().rev().find(|step| step.runs());
        let sent = sent.and_then(|step| step.sent).map(|(sent, size)| {
            let of = |bytes: u64| bytes as f64 / 1e6;
            format!("{:.1} of {:.1} MB sent \u{b7} ", of(sent), of(size))
        });
        let heard = match (self.waits, self.look.answered) {
            (Waits::User, _) => "It waits for you.".into(),
            (Waits::Until(at), _) => {
                let left = at.saturating_duration_since(now).as_secs() + 1;
                format!("Next try in {left} s")
            }
            _ if quiet >= QUIET => format!("No answer for {} s", quiet.as_secs()),
            (_, Some(at)) => {
                let ago = now.saturating_duration_since(at).as_secs();
                format!("Last answer {ago} s ago")
            }
            (_, None) => {
                let so_far = now.saturating_duration_since(self.began).as_secs();
                format!("{so_far} s so far, no answer yet")
            }
        };
        format!("{}{heard}", sent.unwrap_or_default())
    }
}

/// A step in a row: with what its answer said, how often it was made and, while
/// it runs, the longest that it can last.
fn row(step: &Step, now: Instant) -> Row {
    let (mark, time) = match step.state {
        State::Done(took) => (Mark::Done, tenths(took)),
        State::Failed(took) => (Mark::Failed, tenths(took)),
        State::Runs => {
            let ran = now.saturating_duration_since(step.began);
            let most = step.at_most.filter(|most| ran <= *most);
            let most = most.map_or_else(String::new, |m| format!(" of at most {} s", m.as_secs()));
            (Mark::Runs, format!("{} s{most}", ran.as_secs()))
        }
    };
    let mut text = step.what.clone();
    if let Some(found) = &step.found {
        text = format!("{text}: {found}");
    }
    if step.tries > 1 {
        text = format!("{text} (try {})", step.tries);
    }
    // Its words may be another machine's.
    let text = spyc_jar::clean::shown(&text, STEP_AT_MOST);
    Row { mark, text, time }
}

/// The most of a step's words kept.
const STEP_AT_MOST: usize = 160;

fn tenths(took: Duration) -> String {
    format!("{:.1} s", took.as_secs_f64())
}

/// `own` steps with those of the connection to the host, but for what it had
/// done before the start `began`; in the order they were made.
fn joined(own: Look, host: Option<Look>, began: Instant) -> Look {
    let Some(host) = host else {
        return own;
    };
    let lately = |at: Option<Instant>| at.is_none_or(|at| at >= began);
    let mut steps: Vec<Step> = (host.steps.into_iter())
        .filter(|step| lately(step.ended()))
        .chain(own.steps)
        .collect();
    steps.sort_by_key(|step| step.began);
    let answered = host.answered.filter(|at| *at >= began).max(own.answered);
    Look {
        steps,
        answered,
        next_try: own.next_try,
    }
}

/// What the keys do for a start on another host, a program of which `may_run`
/// there; `copies` while spyc's programs are on their way to it.
fn far_keys(waits: Waits, may_run: bool, copies: bool) -> String {
    let closes = if may_run {
        "^a x ends its program there, if it can, and closes the tab."
    } else {
        "^a x closes the tab."
    };
    let restarts = match (waits, may_run) {
        (Waits::User, _) => "^a R tries again. ",
        (_, true) => "^a R ends its program there and starts it again. ",
        (_, false) => "",
    };
    let until = if may_run && waits != Waits::User {
        "spyc goes on asking for as long as the tab is open. "
    } else {
        ""
    };
    let again = if copies {
        "The copy goes on through ^a R, and for the host's other tabs."
    } else {
        ""
    };
    format!("{until}{restarts}{closes} {again}")
        .trim_end()
        .into()
}

const LOCAL_KEYS: &str = "^a R starts the tab again. ^a x closes it.";

impl App {
    /// Show how the start that the tab in view waits for goes. Whether that
    /// changed.
    pub(in crate::app) fn settle_start_steps(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        ctx.scheduler.disarm(Deadline::StartSteps);
        let (shown, next) = match self.start_in_view(now) {
            Ok(None) => (None, None),
            Ok(Some(start)) => start.at(now),
            Err(Busy) => {
                ctx.scheduler.arm(Deadline::StartSteps, now + FRAME);
                return false;
            }
        };
        if let Some(next) = next {
            ctx.scheduler.arm(Deadline::StartSteps, next);
        }
        let changed = shown != self.view.start_steps;
        self.view.start_steps = shown;
        changed
    }

    /// The start whose stand-in the pane shows now.
    fn start_in_view(&self, now: Instant) -> Result<Option<Start>, Busy> {
        if self.state.active_project().pane.pane_hidden
            || self.view.project().scroll_pager.is_some()
        {
            return Ok(None);
        }
        let entry = self.runtime.project().pane_tabs.as_ref();
        let Some(entry) = entry.map(|tabs| &tabs.tabs()[tabs.active_index()]) else {
            return Ok(None);
        };
        let watch = entry.pane.watched_by().filter(|_| entry.pane.starting());
        let Some(steps) = watch.map(crate::pane::jar::Watch::steps) else {
            return Ok(None);
        };
        let (began, said, own) = (steps.began, steps.said(), steps.so_far());
        let Some(far) = &entry.info.far else {
            return Ok(Some(Start {
                began,
                said,
                look: own,
                waits: Waits::Answer,
                keys: LOCAL_KEYS.into(),
            }));
        };
        let (machine, jar) = (far.machine(), far.jar());
        let host = hosts()
            .steps(&machine)?
            .map(|steps: Arc<Steps>| steps.so_far());
        let look = joined(own, host, began);
        let next = if jar.away() {
            hosts().next_try(&machine)
        } else {
            look.next_try
        };
        let waits = match next.filter(|at| *at > now) {
            _ if hosts().waits_for_user(&machine) && !hosts().is_tried(&machine) => Waits::User,
            // A pause too short to read of is a part of the asking.
            Some(at) if !look.steps.iter().any(Step::runs) && at - now > FRAME => Waits::Until(at),
            _ => Waits::Answer,
        };
        let copies = (look.steps.iter()).any(|step| step.runs() && step.sent.is_some());
        Ok(Some(Start {
            began,
            said,
            look,
            waits,
            keys: far_keys(waits, jar.may_run(), copies),
        }))
    }
}

#[cfg(test)]
#[path = "shown_tests.rs"]
mod tests;
