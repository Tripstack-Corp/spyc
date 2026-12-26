//! `^d`, `:upgrade`, and another spyc's request that this one let its session
//! go, met while a tab, `!` command or task is still starting (#2414): they
//! wait for it, then go on by themselves. A handover needs every program in
//! its jar, and one still starting is in it a moment later.
//!
//! Nothing is saved, asked or let go before the wait is over, so giving it up
//! (`Esc`, `^c`) changes nothing. The loop runs on meanwhile: a tab opened or
//! restarted then is waited for too, one closed no more, and one whose start
//! fails holds up nothing once its tab reads as ended. Each pass of the loop
//! looks again ([`App::settle_start_wait`]), after the landings that may have
//! ended the wait, and then asks for the `^d` or `:upgrade` as if it had just
//! been typed, so every other check is made as things then stand. A question
//! on the screen is answered first: a `:q`'s, whose `y` ends spyc as ever.
//!
//! The wait has an end, so that a start that never lands can't hold a `^d` for
//! good, and the clock decides nothing but that: spyc stays, says what it
//! waited for, and may be asked again. Another spyc's request is held for half
//! of what its socket thread waits, the rest being for the save it needs, then
//! answered as it would have been at first.
//!
//! An `:upgrade` in spyc's own jar waits only for what is still being taken
//! back ([`App::still_taken_back`]): the image it becomes takes the jars of
//! those only starting.

use std::sync::mpsc::Sender;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::super::pane_starts::store_wait::STORE_NOTICE_AFTER;
use super::super::route::InputSink;
use super::super::run::RunCtx;
use super::super::scheduler::Deadline;
use super::super::{App, Mode};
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

/// The user's `^d` or `:upgrade`, waiting.
struct Asked {
    leaving: Leaving,
    /// When spyc stops waiting.
    until: Instant,
    /// What it waits for, in words.
    what: String,
}

/// Another spyc's request, its answer waiting.
struct Held {
    command: McpCommand,
    reply: Sender<McpResponse>,
    /// When it is answered whatever is still starting.
    until: Instant,
    /// What it waits for, in words.
    what: String,
}

/// Who sent `command`, for the prompt row and the log.
const fn asker(command: &McpCommand) -> &'static str {
    match command {
        McpCommand::Upgrade => "spyc attach's upgrade",
        _ => "another spyc's :attach",
    }
}

impl App {
    /// Whether `leaving` waits for a start under way, which it then does until
    /// it goes on by itself. Asked again meanwhile, it changes nothing, but an
    /// `:upgrade` takes a `^d`'s place.
    pub(super) fn waits_for_starts(&mut self, leaving: Leaving) -> bool {
        let Some(what) = self.held_up_by(leaving) else {
            self.start_wait().asked = None;
            return false;
        };
        if let Some(asked) = &mut self.start_wait().asked {
            if leaving == Leaving::Upgrade {
                asked.leaving = leaving;
            }
            return true;
        }
        // What was said before it isn't the wait's.
        self.state.flash = None;
        self.state
            .note_event(&format!("{}: waiting for {what}", leaving.verb()));
        self.start_wait().asked = Some(Asked {
            leaving,
            until: Instant::now() + STORE_NOTICE_AFTER,
            what,
        });
        true
    }

    /// Hold `command`, another spyc's request that this one let its session
    /// go or upgrade, while a start under way holds it up; otherwise it comes
    /// back, to be answered now.
    pub(in crate::app) fn hold_for_starts(
        &mut self,
        command: McpCommand,
        reply: Sender<McpResponse>,
    ) -> Option<(McpCommand, Sender<McpResponse>)> {
        let Some((at_most, what)) =
            crate::mcp::held_at_most(&command).zip(self.request_held_up_by(&command))
        else {
            return Some((command, reply));
        };
        let asker = asker(&command);
        self.state
            .note_event(&format!("{asker}: waiting for {what}"));
        self.start_wait().held.push(Held {
            command,
            reply,
            until: Instant::now() + at_most,
            what,
        });
        None
    }

    const fn start_wait(&mut self) -> &mut StartWait {
        &mut self.runtime.handover_state.start_wait
    }

    /// What is still starting that `leaving` waits for; `None` when nothing
    /// is, or when a program outside a jar refuses it, which no wait changes.
    fn held_up_by(&mut self, leaving: Leaving) -> Option<String> {
        self.state.session_name.as_ref()?;
        if self.ends_in_place().is_some() {
            return None;
        }
        if leaving == Leaving::Upgrade && self.runtime.own_jar.is_some() {
            return (self.still_taken_back())
                .or_else(|| self.landed_unended())
                .map(|what| format!("{what} to be taken back from its jar"));
        }
        match self.unjarred()? {
            Unjarred::Starting(what) => Some(format!("{what}'s jar to start")),
            Unjarred::Outside(_) | Unjarred::Unseen(_) => None,
        }
    }

    /// [`Self::held_up_by`], for another spyc's request.
    fn request_held_up_by(&mut self, command: &McpCommand) -> Option<String> {
        match command {
            McpCommand::Upgrade if !self.newer_install().0 => None,
            McpCommand::Upgrade => self.held_up_by(Leaving::Upgrade),
            // It is asked of a session by its jar, named or not.
            McpCommand::Release { .. } if self.ends_in_place().is_none() => {
                match self.unjarred()? {
                    Unjarred::Starting(what) => Some(format!("{what}'s jar to start")),
                    Unjarred::Outside(_) | Unjarred::Unseen(_) => None,
                }
            }
            _ => None,
        }
    }

    /// Go on with what waited for starts that are now over, or stop waiting
    /// at its end; arms the wake for that end while anything waits. Whether
    /// there is anything to draw.
    pub(in crate::app) fn settle_start_wait(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        let drawn = self.settle_asked(now) | self.settle_held(now);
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
        let what = self.held_up_by(leaving);
        let answers_first =
            !matches!(self.state.mode, Mode::Normal) || self.runtime.handover_state.held();
        if what.is_none() && !answers_first {
            self.start_wait().asked = None;
            match leaving {
                Leaving::Detach => self.detach(),
                Leaving::Upgrade => self.runtime.upgrade_pending = true,
            }
            return true;
        }
        let wait = self.start_wait();
        let Some(asked) = wait.asked.as_mut() else {
            return false;
        };
        if now >= asked.until {
            wait.asked = None;
            let (verb, secs) = (leaving.verb(), STORE_NOTICE_AFTER.as_secs());
            self.state.flash_error(match what {
                Some(what) => format!(
                    "{verb}: waited {secs} s for {what}; spyc stays: ask again, or close it first"
                ),
                None => format!("{verb}: waited {secs} s, a question open; spyc stays: ask again"),
            });
            return true;
        }
        match what {
            Some(what) if what != asked.what => {
                asked.what = what;
                true
            }
            _ => false,
        }
    }

    /// [`Self::settle_start_wait`], for other spycs' requests.
    fn settle_held(&mut self, now: Instant) -> bool {
        let mut drawn = false;
        for mut held in std::mem::take(&mut self.start_wait().held) {
            match self.request_held_up_by(&held.command) {
                Some(what) if now < held.until && !self.state.should_quit => {
                    drawn |= what != held.what;
                    held.what = what;
                    self.start_wait().held.push(held);
                }
                _ => {
                    drawn = true;
                    if self.state.should_quit {
                        refuse(held);
                    } else {
                        let answer = self.execute_mcp_command(held.command);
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
    pub(super) fn gives_up_start_wait(&mut self, key: &KeyEvent) -> bool {
        let gives_up = match key.code {
            KeyCode::Esc => key.modifiers.is_empty(),
            KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
            _ => false,
        };
        let wait = self.start_wait();
        let asked = wait.asked.is_some();
        if !gives_up
            || key.kind == KeyEventKind::Release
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
        let said = if let Some(asked) = self.start_wait().asked.take() {
            format!("{}: stopped waiting; spyc stays", asked.leaving.verb())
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
        let wait = &self.runtime.handover_state.start_wait;
        if let Some(asked) = &wait.asked {
            let verb = asked.leaving.verb();
            return Some(format!("{verb} (Esc stops): waiting for {}", asked.what));
        }
        let Held { command, what, .. } = wait.held.first()?;
        let asker = asker(command);
        Some(format!(
            "{asker} (Esc in the list refuses): waiting for {what}"
        ))
    }
}

/// Answer `held` that its session ends here.
fn refuse(held: Held) {
    let _ = held.reply.send(McpResponse::Error {
        message: "it is leaving already".into(),
    });
}
