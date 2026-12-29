//! Whether an agent that has just started is wired, and whether to ask about
//! it: both are in files, so a worker reads them (#2704). The question comes up
//! as the look lands, unless another is up by then, and then once that has
//! closed.

use super::super::landing::spawn_worker;
use super::super::message::Wake;
use super::App;
use crate::pane::RunningAgent;
use crate::state::sessions::AgentKind;
use crate::state::wiring_consent;
use crate::wiring::{self, Env};

/// What a look is of.
#[derive(Clone)]
struct Look {
    kind: AgentKind,
    /// The shell tab the agent was found in, by its id, and the agent's pid.
    found: Option<(String, u32)>,
    /// `WiringWork::answers` as it began.
    answers: u64,
}

/// What a look read.
pub(super) struct Seen {
    look: Look,
    /// Whether an answer is kept for the agent; `true` when nothing could be
    /// read, as nothing is then asked.
    answered: bool,
    /// [`super::hooks_present`].
    hooks: bool,
}

impl App {
    /// The shell tab `id` runs an agent now: note whether its status hooks were
    /// in place, and ask whether to wire it.
    pub(in crate::app) fn wiring_of_found(&mut self, id: String, agent: RunningAgent) {
        self.look_at_wiring(agent.kind, Some((id, agent.pid)));
    }

    /// Look at how `kind` is wired, on a worker. Without a loop to wake, it is
    /// read in place.
    pub(super) fn look_at_wiring(&mut self, kind: AgentKind, found: Option<(String, u32)>) {
        if !wiring::KINDS.contains(&kind) {
            return;
        }
        let answers = self.runtime.wiring.answers;
        let look = Look {
            kind,
            found,
            answers,
        };
        let stopped = Seen {
            look: look.clone(),
            answered: true,
            hooks: false,
        };
        let (kept, env) = (wiring_consent::disk_path(), Env::current());
        let read = move || {
            let answer = kept.and_then(|path| wiring_consent::answer_in(&path, kind));
            let status =
                (env.filter(|_| answer == Some(true))).and_then(|env| wiring::status(kind, &env));
            Seen {
                look,
                answered: answer.is_some(),
                hooks: status.is_some_and(|status| status.hooks.in_place()),
            }
        };
        if self.runtime.pane_wake_tx.is_none() {
            self.take_look(read());
            return;
        }
        let looks = self
            .runtime
            .wiring
            .looks
            .sender(self.runtime.pane_wake_tx.clone(), Wake::Wiring);
        spawn_worker(looks, read, move |_| stopped);
    }

    /// Take in the looks that landed. Whether there is anything to draw: a
    /// question, or hooks found in place, which the agent strip says.
    pub(super) fn apply_wiring_looks(&mut self) -> bool {
        let mut draws = false;
        for seen in self.runtime.wiring.looks.drain() {
            draws |= self.take_look(seen);
        }
        draws
    }

    fn take_look(&mut self, seen: Seen) -> bool {
        let Look {
            kind,
            found,
            answers,
        } = seen.look;
        let mut draws = false;
        if let Some((id, pid)) = found {
            let mut entries =
                (self.runtime.every_tab_set_mut()).flat_map(|(_, tabs)| tabs.tabs_mut().iter_mut());
            let ran = entries.find(|entry| entry.info.id == id);
            if let Some(info) = ran.map(|entry| &mut entry.info)
                && info
                    .running
                    .is_some_and(|now| now.pid == pid && now.kind == kind)
            {
                draws = info.status_hooks_at_spawn != seen.hooks;
                info.status_hooks_at_spawn = seen.hooks;
            }
        }
        // The user has answered since: maybe for this agent.
        if answers != self.runtime.wiring.answers {
            self.offer_wiring(kind);
            return draws;
        }
        if seen.answered {
            return draws;
        }
        self.ask_to_wire(kind) || draws
    }
}
