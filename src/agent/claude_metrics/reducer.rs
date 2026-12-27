//! Folds a Claude Code transcript's events into the HUD's [`Snapshot`]: usage
//! counted once per message however many content blocks repeat it, the context's
//! size forgotten at a compaction while lifetime totals keep, tool counts by
//! name, the plan from `TodoWrite` or `TaskCreate`/`TaskUpdate`, and Code
//! Mode's scripts.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use jiff::Timestamp;

use super::records::{Event, TaskOutcome, ToolCall};
use super::{Compaction, Mode, Plan, Sample, Snapshot, Tool, ToolCount, ToolStatus, Usage};
use crate::agent::metrics::{MAX_TOOLS, count_tool, replace};
use crate::agent::turn_facts::{CallLine, CallState};

/// How many message ids are remembered to deduplicate their records. A
/// message's records are written together, so a short window is enough.
const RECENT_MESSAGES: usize = 64;
/// The most failed `Agent` calls remembered: enough for the subagents shown.
const MAX_FAILED_AGENT_CALLS: usize = 64;
/// The most scripts remembered as running.
const MAX_RUNNING_SCRIPTS: usize = 64;
/// The id Claude Code gives the virtual `REPL` call it adds when a script throws.
const SCRIPT_THREW: &str = "repl-error-";

/// Folds transcript events in file order. A message's usage counts once
/// however many records repeat it; a compaction ends what is known about the
/// context but not the totals.
#[derive(Default)]
pub struct Reducer {
    snapshot: Snapshot,
    recent: VecDeque<(String, Usage)>,
    tools: BTreeMap<String, Tool>,
    tools_incomplete: bool,
    mode: Mode,
    mode_at: Option<Timestamp>,
    /// The latest timestamp folded, which dates the untimed records.
    clock: Option<Timestamp>,
    compacted_at: Option<Timestamp>,
    /// Accumulated from `TaskCreate`/`TaskUpdate`, independently of whatever
    /// `TodoWrite`'s own full-list reports hold — published to
    /// `snapshot.plan` either way, latest timestamp winning.
    task_plan: Plan,
    /// The eval ids of scripts started in the background and not yet finished.
    running_scripts: BTreeSet<u64>,
}

impl Reducer {
    pub fn snapshot(&self) -> Snapshot {
        let mut result = self.snapshot.clone();
        result.tools = self.tools.values().cloned().collect();
        result.tools.sort_by_key(|tool| tool.at);
        result.tools_complete = !self.tools_incomplete;
        result.scripts.running = u32::try_from(self.running_scripts.len()).unwrap_or(u32::MAX);
        result
            .tool_counts
            .sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
        result
            .scripts
            .tools
            .sort_by(|a, b| b.calls.cmp(&a.calls).then_with(|| a.name.cmp(&b.name)));
        result.mode = (self.mode != Mode::default())
            .then(|| self.mode_at.or(self.clock))
            .flatten()
            .map(|at| Sample {
                at,
                value: self.mode.clone(),
            });
        result
    }

    pub fn fold(&mut self, event: Event) {
        match event {
            Event::Assistant {
                at,
                message_id,
                model,
                effort,
                usage,
                calls,
            } => {
                self.tick(at);
                if model.is_some() || effort.is_some() {
                    if model.is_some() {
                        self.mode.model = model;
                    }
                    if effort.is_some() {
                        self.mode.effort = effort;
                    }
                    self.mode_at = Some(at);
                }
                if let Some(usage) = usage {
                    self.fold_usage(message_id, usage, at);
                }
                for call in calls {
                    self.fold_call(call, at);
                }
            }
            Event::Results {
                at,
                results,
                task,
                dispatched,
                refused,
            } => {
                self.tick(at);
                if let Some(eval) = dispatched {
                    self.running_scripts.insert(eval);
                    if self.running_scripts.len() > MAX_RUNNING_SCRIPTS {
                        self.running_scripts.pop_first();
                    }
                }
                for (id, failed) in results {
                    self.fold_call_line(&id, refused, at);
                    self.fold_result(&id, failed, at);
                }
                if let Some(task) = task {
                    self.fold_task(task, at);
                }
            }
            Event::PermissionMode(mode) => {
                self.mode.permission_mode = Some(mode);
                self.mode_at = self.clock;
            }
            Event::CodeMode(on) => {
                self.mode.code_mode = Some(on);
                self.mode_at = self.clock;
            }
            Event::ScriptEnded { at, eval, ms } => {
                self.tick(at);
                self.running_scripts.remove(&eval);
                if let Some(ms) = ms {
                    let scripts = &mut self.snapshot.scripts;
                    replace(&mut scripts.latest_ms, at, ms);
                    scripts.longest_ms = Some(scripts.longest_ms.map_or(ms, |most| most.max(ms)));
                }
            }
            Event::Compaction { at, compaction } => self.fold_compaction(at, compaction),
            Event::TurnBegan { at, prompt } => self.snapshot.turns.began(prompt, at),
            Event::TurnEnded { at } => self.snapshot.turns.ended(at),
            Event::TurnInterrupted { at, prompt } => self.snapshot.turns.interrupted(prompt, at),
            Event::CallStarted { at, id, name } => self.snapshot.turns.call(CallLine {
                id,
                tool: name,
                state: CallState::Started,
                at,
            }),
        }
    }

    fn tick(&mut self, at: Timestamp) {
        self.clock = Some(self.clock.map_or(at, |clock| clock.max(at)));
    }

    fn fold_usage(&mut self, id: String, usage: Usage, at: Timestamp) {
        let snapshot = &mut self.snapshot;
        if let Some((_, seen)) = self.recent.iter_mut().find(|(seen, _)| *seen == id) {
            // A repeat replaces what its message counted; it never adds to it.
            snapshot.totals = snapshot.totals.saturating_sub(*seen).saturating_add(usage);
            *seen = usage;
        } else {
            snapshot.totals = snapshot.totals.saturating_add(usage);
            snapshot.messages = snapshot.messages.saturating_add(1);
            self.recent.push_back((id, usage));
            if self.recent.len() > RECENT_MESSAGES {
                self.recent.pop_front();
            }
        }
        replace(&mut snapshot.request, at, usage);
        if self.compacted_at.is_none_or(|cut| at > cut) {
            replace(&mut snapshot.context_tokens, at, usage.context());
        }
    }

    fn fold_call(&mut self, call: ToolCall, at: Timestamp) {
        if let Some(plan) = call.plan {
            replace(&mut self.snapshot.plan, at, plan);
        }
        if self.tools.contains_key(&call.id) {
            return;
        }
        if call.background {
            self.snapshot.background_calls = self.snapshot.background_calls.saturating_add(1);
        }
        if matches!(call.name.as_deref(), Some("Agent" | "Task")) {
            self.snapshot.subagent_calls = self.snapshot.subagent_calls.saturating_add(1);
        }
        // A script that threw is the `REPL` call already counted, failing.
        let threw = call.in_script && call.id.starts_with(SCRIPT_THREW);
        let scripts = &mut self.snapshot.scripts;
        if threw {
            scripts.failed = scripts.failed.saturating_add(1);
        } else if call.in_script {
            scripts.calls = scripts.calls.saturating_add(1);
            let count = count_tool(&mut scripts.tools, call.name.as_deref());
            count.calls = count.calls.saturating_add(1);
        } else if call.name.as_deref() == Some("REPL") {
            scripts.started = scripts.started.saturating_add(1);
        }
        let count = self.count(call.name.as_deref());
        if !threw {
            count.calls = count.calls.saturating_add(1);
        }
        self.tools.insert(
            call.id,
            Tool {
                name: call.name,
                status: ToolStatus::Started,
                at,
                background: call.background,
                in_script: call.in_script && !threw,
            },
        );
        if self.tools.len() > MAX_TOOLS {
            // The oldest observation is evicted, not an arbitrary map entry.
            if let Some(id) = self
                .tools
                .iter()
                .min_by_key(|(_, tool)| tool.at)
                .map(|(id, _)| id.clone())
            {
                self.tools.remove(&id);
            }
            self.tools_incomplete = true;
        }
    }

    /// A call's result for the dot. One of a call the read never saw has no
    /// name, so it answers no question.
    fn fold_call_line(&mut self, id: &str, refused: bool, at: Timestamp) {
        if let Some(tool) = self.tools.get(id).and_then(|tool| tool.name.clone()) {
            let state = if refused {
                CallState::Refused
            } else {
                CallState::Finished
            };
            self.snapshot.turns.call(CallLine {
                id: id.to_owned(),
                tool,
                state,
                at,
            });
        }
    }

    fn fold_result(&mut self, id: &str, failed: bool, at: Timestamp) {
        let Some(tool) = self.tools.get_mut(id) else {
            // Started before the read, or already evicted: it can't be named.
            self.tools_incomplete = true;
            return;
        };
        tool.at = tool.at.max(at);
        if tool.status == ToolStatus::Failed {
            return;
        }
        tool.status = if failed {
            ToolStatus::Failed
        } else {
            ToolStatus::Completed
        };
        if failed {
            let name = tool.name.clone();
            if matches!(name.as_deref(), Some("Agent" | "Task")) {
                let calls = &mut self.snapshot.failed_agent_calls;
                calls.push(id.to_owned());
                let over = calls.len().saturating_sub(MAX_FAILED_AGENT_CALLS);
                calls.drain(..over);
            }
            if tool.in_script {
                let count = count_tool(&mut self.snapshot.scripts.tools, name.as_deref());
                count.failed = count.failed.saturating_add(1);
            }
            let count = self.count(name.as_deref());
            count.failed = count.failed.saturating_add(1);
        }
    }

    /// The tally for `name`, bounded as [`count_tool`] describes.
    fn count(&mut self, name: Option<&str>) -> &mut ToolCount {
        count_tool(&mut self.snapshot.tool_counts, name)
    }

    /// `TaskCreate` starts a task `pending`; `TaskUpdate`'s own `from`/`to`
    /// moves it, so no per-task state is kept here to derive the delta.
    fn fold_task(&mut self, task: TaskOutcome, at: Timestamp) {
        match task {
            TaskOutcome::Created => {
                self.task_plan.pending = self.task_plan.pending.saturating_add(1);
            }
            TaskOutcome::StatusChanged { from, to } => {
                if let Some(slot) = Self::plan_slot(&mut self.task_plan, &from) {
                    *slot = slot.saturating_sub(1);
                }
                if let Some(slot) = Self::plan_slot(&mut self.task_plan, &to) {
                    *slot = slot.saturating_add(1);
                }
            }
        }
        replace(&mut self.snapshot.plan, at, self.task_plan);
    }

    /// Which count `status` names, for an enum closed by `TaskList`'s own
    /// description; an unrecognized value is dropped rather than guessed.
    fn plan_slot<'a>(plan: &'a mut Plan, status: &str) -> Option<&'a mut u32> {
        match status {
            "pending" => Some(&mut plan.pending),
            "in_progress" => Some(&mut plan.in_progress),
            "completed" => Some(&mut plan.completed),
            _ => None,
        }
    }

    fn fold_compaction(&mut self, at: Timestamp, compaction: Compaction) {
        self.tick(at);
        self.snapshot.compactions = self.snapshot.compactions.saturating_add(1);
        if self.compacted_at.is_none_or(|old| at >= old) {
            self.compacted_at = Some(at);
            if self
                .snapshot
                .context_tokens
                .as_ref()
                .is_some_and(|sample| sample.at <= at)
            {
                self.snapshot.context_tokens = None;
            }
            replace(&mut self.snapshot.compaction, at, compaction);
        }
    }
}
