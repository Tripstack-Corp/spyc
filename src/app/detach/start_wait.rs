//! `^d`, `:upgrade`, and another spyc's request that this one let its session
//! go, met while a tab, `!` command or task is still starting (#2414): they
//! wait for it, then go on by themselves. A handover needs every program in
//! its jar, and one still starting is in it a moment later.
//!
//! Nothing is saved, asked or let go before the wait is over, so giving it up
//! (`Esc`, `^c`) changes nothing. The loop runs on meanwhile: a tab opened or
//! restarted then is waited for too, and one whose start fails holds up nothing
//! once its tab reads as ended. Each pass of the loop looks again
//! ([`App::settle_start_wait`]), after the landings that may have ended the
//! wait, and then asks for the `^d` or `:upgrade` as if it had just been typed,
//! so every other check is made as things then stand. A question on the screen
//! is answered first: a `:q`'s, whose `y` ends spyc as ever. It goes on so only
//! for a user who did nothing meanwhile (`at_work`).
//!
//! The start of a tab, `!` command or task closed meanwhile is waited for too,
//! here, where the wait can be given up: spyc never leaves with a start going
//! that nothing names. Such a start gives up at its next look, and what it
//! began is ended. An open editor is refused for at once: no wait saves its
//! words.
//!
//! The wait has an end, so that a start that never lands can't hold a `^d` for
//! good, and the clock decides nothing but that: spyc stays, says what it
//! waited for, and may be asked again. Another spyc's request is held for half
//! of what its socket thread waits, the rest being for the save it needs, then
//! answered as it would have been at first.
//!
//! An `:upgrade` in spyc's own jar waits only for what is still being taken
//! back ([`App::still_taken_back`]), and for a closed tab's start: the image it
//! becomes takes the jars of those only starting.

use std::sync::mpsc::Sender;
use std::time::Instant;

use crossterm::event::KeyEvent;

use super::super::pane_starts::store_wait::STORE_NOTICE_AFTER;
use super::super::route::InputSink;
use super::super::run::RunCtx;
use super::super::scheduler::Deadline;
use super::super::{App, Mode};
use super::at_work::stops;
use super::{Leaving, Unjarred};
use crate::mcp_cmd::{McpCommand, McpResponse};

/// What waits for the starts under way.
#[derive(Default)]
pub(in crate::app) struct StartWait {
    /// The user's `^d` or `:upgrade`.
    asked: Option<Asked>,
    /// Other spycs' requests, not yet answered.
    held: Vec<Held>,
}

/// A start that holds up what waits.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HeldUp {
    /// `the tab X`, `the capture X` or `task N`, its jar starting.
    Starting(String),
    /// The same, its jar being taken back.
    TakenBack(String),
    /// `a closed tab` or `a closed capture`, its start not ended yet.
    Closed(&'static str),
}

impl HeldUp {
    /// What is waited for, in words.
    fn said(&self) -> String {
        match self {
            Self::Starting(what) => format!("{what}'s jar to start"),
            Self::TakenBack(what) => format!("{what} to be taken back from its jar"),
            Self::Closed(what) => format!("{what}'s start to end"),
        }
    }

    /// What helps `leaving` once it has taken this long. A closed tab's start
    /// ends at its own next look, for a `:q` as for a `^d`.
    fn helps(&self, leaving: Leaving) -> String {
        let command = leaving.command();
        match self {
            Self::Starting(_) | Self::TakenBack(_) => format!("close it, then {command}"),
            Self::Closed(_) => format!("{command} waits for it again"),
        }
    }
}

/// The user's `^d` or `:upgrade`, waiting.
struct Asked {
    leaving: Leaving,
    /// When spyc stops waiting.
    until: Instant,
    what: HeldUp,
}

/// Another spyc's request, its answer waiting.
struct Held {
    request: McpCommand,
    reply: Sender<McpResponse>,
    /// When it is answered whatever is still starting.
    until: Instant,
    what: HeldUp,
    /// How much the user had done here when it came.
    typed: u64,
}

/// Who sent `request`, for the prompt row and the log.
const fn asker(request: &McpCommand) -> &'static str {
    match request {
        McpCommand::Upgrade { .. } => "spyc attach's upgrade",
        _ => "another spyc's :attach",
    }
}

impl App {
    /// Whether `leaving` waits for a start under way, which it then does until
    /// it goes on by itself. Asked again meanwhile, it goes on for a user who
    /// had done something since, and an `:upgrade` takes a `^d`'s place.
    pub(super) fn waits_for_starts(&mut self, leaving: Leaving) -> bool {
        let Some(what) = self.held_up_by(leaving) else {
            self.start_wait().asked = None;
            return false;
        };
        self.asks_now();
        if let Some(asked) = &mut self.start_wait().asked {
            if leaving == Leaving::Upgrade {
                asked.leaving = leaving;
            }
            return true;
        }
        // What was said before it isn't the wait's.
        self.state.flash = None;
        let (verb, waits) = (leaving.verb(), what.said());
        self.state
            .note_event(&format!("{verb}: waiting for {waits}"));
        self.waits_anew();
        self.start_wait().asked = Some(Asked {
            leaving,
            until: Instant::now() + STORE_NOTICE_AFTER,
            what,
        });
        true
    }

    /// Hold `request`, another spyc's, that this one let its session
    /// go or upgrade, while a start under way holds it up; otherwise it comes
    /// back, to be answered now.
    pub(in crate::app) fn hold_for_starts(
        &mut self,
        request: McpCommand,
        reply: Sender<McpResponse>,
    ) -> Option<(McpCommand, Sender<McpResponse>)> {
        let Some((at_most, what)) =
            crate::mcp::held_at_most(&request).zip(self.request_held_up_by(&request))
        else {
            return Some((request, reply));
        };
        let asker = asker(&request);
        self.state
            .note_event(&format!("{asker}: waiting for {}", what.said()));
        let typed = self.typed_so_far();
        self.start_wait().held.push(Held {
            request,
            reply,
            until: Instant::now() + at_most,
            what,
            typed,
        });
        None
    }

    const fn start_wait(&mut self) -> &mut StartWait {
        &mut self.runtime.handover_state.start_wait
    }

    /// Whether a `^d` now would wait for a start before anything else.
    pub(super) fn a_detach_would_wait(&mut self) -> bool {
        self.held_up_by(Leaving::Detach).is_some()
    }

    /// What `leaving` waits for; `None` when nothing is starting, or when it
    /// is refused whatever starts.
    fn held_up_by(&mut self, leaving: Leaving) -> Option<HeldUp> {
        self.state.session_name.as_ref()?;
        if self.refused_whatever_starts() {
            return None;
        }
        self.start_under_way(leaving)
    }

    /// Whether what would end with spyc refuses a handover, which no wait
    /// changes, or a `/resume` still to be typed, which isn't waited for: it
    /// may come long after its tab's start.
    fn refused_whatever_starts(&mut self) -> bool {
        self.ends_in_place().is_some()
            || self.open_in_front().is_some()
            || self.not_in_its_conversation().is_some()
    }

    /// The user's own `^d` or `:upgrade`, waiting or begun by a wait's end, as
    /// a refusal of another's request says it: that one would go with this one
    /// when a key here calls it off, whoever asked having been told yes.
    pub(super) fn leaves_already(&self) -> Option<String> {
        let waits = &self.runtime.handover_state.start_wait.asked;
        let reads = self.awaits_reads().then_some(Leaving::Detach);
        let leaving = (waits.as_ref().map(|a| a.leaving))
            .or(reads)
            .or_else(|| self.began())?;
        Some(format!("its user's own {} is under way", leaving.key()))
    }

    /// The start under way that holds `leaving` up, whatever else refuses it.
    fn start_under_way(&mut self, leaving: Leaving) -> Option<HeldUp> {
        let what = if leaving == Leaving::Upgrade && self.runtime.own_jar.is_some() {
            (self.still_taken_back())
                .or_else(|| self.landed_unended())
                .map(HeldUp::TakenBack)
        } else {
            self.starting_now()
        };
        what.or_else(|| self.closed_start().map(HeldUp::Closed))
    }

    /// The tab, capture or task whose jar is starting.
    fn starting_now(&mut self) -> Option<HeldUp> {
        match self.unjarred()? {
            Unjarred::Starting(what) => Some(HeldUp::Starting(what)),
            Unjarred::Outside(_) | Unjarred::Unseen(_) => None,
        }
    }

    /// [`Self::held_up_by`], for another spyc's request.
    fn request_held_up_by(&mut self, request: &McpCommand) -> Option<HeldUp> {
        match request {
            // Refused, as `accept_upgrade` then says.
            McpCommand::Upgrade { .. }
                if self.leaves_already().is_some() || !self.newer_install().0 =>
            {
                None
            }
            McpCommand::Upgrade { .. } => self.held_up_by(Leaving::Upgrade),
            // It is asked of a session by its jar, named or not.
            McpCommand::Release { .. } if !self.refused_whatever_starts() => {
                self.start_under_way(Leaving::Detach)
            }
            _ => None,
        }
    }

    /// `what`, no longer waited for, as it now stands.
    fn over(&mut self, what: &HeldUp) -> String {
        match what {
            HeldUp::Starting(what) if self.runs_in_a_jar(what) => format!("{what} has started"),
            HeldUp::TakenBack(what) if self.runs_in_a_jar(what) => {
                format!("{what} is taken back")
            }
            HeldUp::Starting(what) | HeldUp::TakenBack(what) => {
                format!("{what} isn't starting any more")
            }
            HeldUp::Closed(what) => format!("{what}'s start has ended"),
        }
    }

    /// Go on with what waited for starts that are now over, or stop waiting
    /// at its end; arms the wake for that end while anything waits. Whether
    /// there is anything to draw.
    pub(in crate::app) fn settle_start_wait(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        let drawn = self.settle_asked(now) | self.settle_held(now) | self.say_why_it_stayed();
        match self.start_wait_end() {
            Some(end) => ctx.scheduler.arm(Deadline::StartWait, end),
            None => ctx.scheduler.disarm(Deadline::StartWait),
        }
        drawn
    }

    /// When the first of what waits stops waiting.
    pub(in crate::app) fn start_wait_end(&self) -> Option<Instant> {
        let wait = &self.runtime.handover_state.start_wait;
        let ends = (wait.asked.iter().map(|a| a.until)).chain(wait.held.iter().map(|h| h.until));
        ends.min()
    }

    /// [`Self::settle_start_wait`], for the user's `^d` or `:upgrade`.
    fn settle_asked(&mut self, now: Instant) -> bool {
        let Some(leaving) = self.start_wait().asked.as_ref().map(|a| a.leaving) else {
            return false;
        };
        let what = self.start_under_way(leaving);
        let answers_first =
            !matches!(self.state.mode, Mode::Normal) || self.runtime.handover_state.held();
        // An input read and not yet taken may say the user is at work.
        if what.is_none() && !answers_first && !self.input_waits() {
            return self.starts_are_over(leaving);
        }
        let ended = (self.start_wait().asked.as_ref()).is_some_and(|a| now >= a.until);
        if ended {
            self.start_wait().asked = None;
            let (verb, secs) = (leaving.verb(), STORE_NOTICE_AFTER.as_secs());
            self.state.flash_error(match what {
                Some(what) => format!(
                    "{verb}: waited {secs} s for {}; spyc stays: {}",
                    what.said(),
                    what.helps(leaving)
                ),
                None => format!("{verb}: waited {secs} s with a question open; ask again"),
            });
            return true;
        }
        let Some(asked) = self.start_wait().asked.as_mut() else {
            return false;
        };
        match what {
            Some(what) if what != asked.what => {
                asked.what = what;
                true
            }
            _ => false,
        }
    }

    /// Nothing holds the user's `leaving` up any more: it goes on, or for a
    /// user at work spyc stays and says so.
    fn starts_are_over(&mut self, leaving: Leaving) -> bool {
        let Some(asked) = self.start_wait().asked.take() else {
            return false;
        };
        let over = self.over(&asked.what);
        if self.at_work() {
            self.stays_at_work(leaving, &over);
            return true;
        }
        match leaving {
            Leaving::Detach => {
                self.detach_unless_held_up();
                if self.runtime.handover_state.asked {
                    self.begun_by_the_wait(leaving, over);
                } else if let Mode::Prompting(question) = &mut self.state.mode {
                    // It came by itself: a key typed ahead isn't its answer.
                    question.hold_until_drawn();
                }
            }
            Leaving::Upgrade => {
                self.runtime.upgrade_pending = true;
                self.begun_by_the_wait(leaving, over);
            }
        }
        true
    }

    /// [`Self::settle_start_wait`], for other spycs' requests. One is granted
    /// only with nothing typed here since it came, taken yet or not.
    fn settle_held(&mut self, now: Instant) -> bool {
        let mut drawn = false;
        for mut held in std::mem::take(&mut self.start_wait().held) {
            let waits = now < held.until && !self.state.should_quit;
            match self.request_held_up_by(&held.request) {
                Some(what) if waits => {
                    drawn |= what != held.what;
                    held.what = what;
                    self.start_wait().held.push(held);
                }
                None if waits && self.input_waits() => self.start_wait().held.push(held),
                None if waits && self.typed_since(held.typed) => {
                    drawn = true;
                    let (asker, over) = (asker(&held.request), self.over(&held.what));
                    let _ = held.reply.send(McpResponse::Error {
                        message: "its user is at work there, so it stays: ask again".into(),
                    });
                    self.stays_saying(format!(
                        "{asker}: you're at work, so spyc keeps its session: {over}"
                    ));
                }
                _ => {
                    drawn = true;
                    if self.state.should_quit {
                        refuse(held);
                    } else {
                        let answer = self.execute_mcp_command(held.request);
                        let _ = held.reply.send(answer);
                    }
                }
            }
        }
        drawn
    }

    /// Answer, as spyc quits, the requests that wait: it goes, handing
    /// nothing over.
    pub(in crate::app) fn refuse_held_requests(&mut self) {
        std::mem::take(&mut self.start_wait().held)
            .into_iter()
            .for_each(refuse);
    }

    /// Whether `key` gives a wait up: `Esc` or `^c`, from the list, and for
    /// the user's own `^d` or `:upgrade` from the pane too, where it then
    /// doesn't reach the program. A prompt, a pager, a menu and a chord begun
    /// keep theirs.
    pub(in crate::app) fn gives_up_start_wait(&mut self, key: &KeyEvent) -> bool {
        let begun =
            self.a_wait_began_it() && !self.runtime.handover_state.held() || self.awaits_reads();
        let wait = self.start_wait();
        let asked = wait.asked.is_some() || begun;
        if !stops(key)
            || (!asked && wait.held.is_empty())
            || self.state.resolver.pending_display().is_some()
        {
            return false;
        }
        match self.keys_go_to() {
            InputSink::Resolver => {}
            InputSink::BottomPane | InputSink::PaneExitedFlash if asked => {}
            _ => return false,
        }
        // It never comes to `handle_input`, where any other key does this.
        self.forget_detach_ask();
        let waited = (self.start_wait().asked.take().map(|asked| asked.leaving))
            .or_else(|| self.ends_read_wait().map(|_| Leaving::Detach))
            .or_else(|| self.call_off().map(|(leaving, _)| leaving));
        let said = if let Some(leaving) = waited {
            format!("{}: stopped waiting; spyc stays", leaving.verb())
        } else {
            for held in std::mem::take(&mut self.start_wait().held) {
                let _ = held.reply.send(McpResponse::Error {
                    message: "its user kept it, so it stays".into(),
                });
            }
            "attach: refused; spyc keeps its session".into()
        };
        self.state.flash_info(said);
        true
    }

    /// The prompt row's line while something waits for a start. How to stop
    /// comes first, where a long name can't push it off.
    pub(in crate::app) fn start_wait_notice(&self) -> Option<String> {
        if let Some(reads) = self.read_wait_notice() {
            return Some(reads);
        }
        let wait = &self.runtime.handover_state.start_wait;
        if let Some(asked) = &wait.asked {
            let (verb, what) = (asked.leaving.verb(), asked.what.said());
            return Some(if self.at_work() {
                let key = asked.leaving.key();
                format!("{verb} (Esc stops, {key} asks again): waiting for {what}")
            } else {
                format!("{verb} (Esc stops): waiting for {what}")
            });
        }
        let Held { request, what, .. } = wait.held.first()?;
        let asker = asker(request);
        Some(format!(
            "{asker} (Esc in the list refuses): waiting for {}",
            what.said()
        ))
    }
}

/// Answer `held` that its session ends here.
fn refuse(held: Held) {
    let _ = held.reply.send(McpResponse::Error {
        message: "it is leaving already".into(),
    });
}
