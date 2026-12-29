//! Agents launched inside shell tabs (#544). A shell tab carries the agent env
//! (`SPYC_MCP_SOCK` + `SPYC_PANE_ID`), so an agent typed into it can reach spyc
//! and name the tab. And because spyc learns which agent runs only after it has
//! started, while agents read their MCP config (and codex and agy their hooks)
//! at startup, a shell tab in a project that has consented to status hooks gets
//! every supported agent's config written up front.
//!
//! A look reads the processes of the tab's foreground group, so it is taken on
//! a worker, every tab that is due in one batch, one batch at a time. What it
//! saw is applied to the tab it was taken of, by its id: one that has closed
//! since, or that `^a R` gave a new program, takes nothing from it.

use std::time::{Duration, Instant};

use super::landing::{Landing, spawn_worker};
use super::scheduler::Deadline;
use super::state::ProjectId;
use super::{App, RunCtx, Wake};
use crate::pane::{RunningAgent, TabInfo};

/// How long after a shell tab's output to look at its foreground: long enough
/// for a program the user just launched to have started.
const SETTLE: Duration = Duration::from_millis(300);

/// The least time between two looks at one tab while its output streams. An
/// agent's TUI redraws constantly, so looking on every burst would cost a scan
/// per frame; this costs at most one a second, and none while the tab is idle.
const MIN_INTERVAL: Duration = Duration::from_secs(1);

/// How many looks in a row may find an argv unread before the names decide. A
/// process mid-`exec` has its argv by the next look; one whose argv never
/// reads, as another user's may not, isn't looked at for ever.
const UNREAD_LOOKS: u8 = 5;

/// Output in a shell tab may mean it started, stopped or ended an agent: look
/// at its foreground `SETTLE` from now, but not within `MIN_INTERVAL` of the
/// last look. A look already scheduled stands.
pub(super) fn schedule_look(info: &mut TabInfo, now: Instant) {
    if info.fg_check_due.is_none() {
        let earliest = info.fg_checked_at.map_or(now, |at| at + MIN_INTERVAL);
        info.fg_check_due = Some((now + SETTLE).max(earliest));
    }
}

/// A program report in a shell tab's output: with a job in front as it
/// lands, the report is the job's, so the shell back in front ends it though
/// no look caught the job running, as when a quick `^C` beats the first one.
///
/// A report that lands with the shell in front is left alone. It may be a
/// job's that ended before spyc read it, but it may as well be a running
/// background job's, or the shell's own (a tab running `sh build.sh` is a
/// shell tab, and its script reports as the shell): the output doesn't say
/// which process wrote it, and the tab's session looks the same for an
/// ended job and for a script, so dropping it would end reports that still
/// hold. Such a report stays until the program reports again, or a job the
/// shell runs later ends (#1729).
pub(super) fn note_report(info: &mut TabInfo, pane: &crate::pane::Pane) {
    if job_in_front(pane).is_some() {
        info.fg_job = true;
    }
}

/// The looks a worker is taking, and where what it saw lands.
#[derive(Default)]
pub struct Looks {
    /// A batch is with a worker.
    out: bool,
    landed: Landing<Vec<Looked>>,
}

#[cfg(test)]
mod for_tests {
    use super::{Looks, Wake};

    impl Looks {
        /// Wait for the batch that is out to land, for the next settle to apply.
        pub fn wait(&mut self) {
            assert!(self.out, "no look is out");
            self.landed.wait_for_one();
        }

        /// A batch that is out until the caller lands it, seeing nothing.
        pub fn hold(&mut self) -> impl FnOnce() + use<> {
            self.out = true;
            let batch = self.landed.sender(None, Wake::ShellAgents);
            move || drop(batch.send(Vec::new()))
        }
    }
}

/// One look to take: the tab it is of, and what decides what it sees.
struct Look {
    project: ProjectId,
    tab: String,
    /// The foreground group of a tab whose shell has a job in front.
    job: Option<u32>,
    running: Option<RunningAgent>,
    by_names: bool,
}

/// What a [`Look`] at the tab `tab` saw.
struct Looked {
    project: ProjectId,
    tab: String,
    /// It found a program whose argv reads empty.
    unread: bool,
    change: Change,
}

impl Look {
    /// What the tab's pty foreground holds (as [`seen`] says it, or
    /// `by_names`), and how that changes what it runs.
    fn take(self) -> Looked {
        let judge = if self.by_names { seen_by_names } else { seen };
        let seen = self
            .job
            .map_or(Seen::Shell, |job| judge(&crate::proc_group::members(job)));
        let alive = (self.running).is_some_and(|r| crate::proc_group::alive(r.pid));
        Looked {
            project: self.project,
            tab: self.tab,
            unread: seen == Seen::Unread,
            change: transition(self.running, seen, alive),
        }
    }
}

/// The job in front of the tab's shell, by its group: the shell is its own
/// group's leader, so a foreground group other than its pid is a job it runs.
fn job_in_front(pane: &crate::pane::Pane) -> Option<u32> {
    let (shell, front) = (pane.process_id()?, pane.foreground_pgrp()?);
    (front != shell).then_some(front)
}

/// Everything a tab learned about an agent that has gone or been replaced: its
/// reports and scrape, its activity, and its session. None of it describes
/// the next one.
fn forget_agent(info: &mut TabInfo) {
    info.reported = None;
    info.last_reported = None;
    info.last_report_ignored = None;
    info.turn_open = false;
    info.held_waiting = None;
    info.questions.clear();
    info.behind = None;
    info.recent_hook_events.clear();
    info.scrape_status = None;
    info.scrape_dirty = false;
    info.scrape_pending_at = None;
    info.activity = crate::pane::AgentActivity::Unknown;
    info.notified = crate::pane::AgentActivity::Unknown;
    info.unseen_done = None;
    info.later.heard();
    info.live_session_id = None;
    info.statusline = None;
    info.esc = crate::pane::tabs::EscWatch::default();
    info.claude_credential = None;
    info.codex_session_id = None;
    info.codex_home = None;
    info.claude_home = None;
    info.pending_resume_send = None;
    info.conversation_saved = false;
    info.status_hooks_restart_needed = false;
}

impl App {
    /// Send a worker to look at every shell tab whose look is due, in every
    /// project, and apply what the last batch saw. Armed only while a look is
    /// pending, so an idle spyc does no work. `&mut` settle step, PRE-recv.
    /// Returns whether any tab changed.
    pub(crate) fn settle_shell_agents(&mut self, now: Instant, ctx: &mut RunCtx) -> bool {
        let landed = self.runtime.shell_looks.landed.drain();
        self.runtime.shell_looks.out &= landed.is_empty();
        let mut changed = self.apply_looks(landed, now);
        let mut looks = Vec::new();
        // A look due while a batch is out waits for it, not for a clock: its
        // landing wakes the loop.
        let out = self.runtime.shell_looks.out;
        for (project, tabs) in self.runtime.every_tab_set_mut() {
            for entry in tabs.tabs_mut() {
                if out || entry.info.fg_check_due.is_none_or(|due| due > now) {
                    continue;
                }
                entry.info.fg_check_due = None;
                entry.info.fg_checked_at = Some(now);
                let job = job_in_front(&entry.pane);
                if entry.info.fg_job && job.is_none() {
                    // No shell here marks its prompt (OSC 133): the
                    // shell back in front is the prompt's mark.
                    entry
                        .info
                        .program
                        .apply(&crate::pane::engine::ProgramEvent::PromptStart);
                    changed = true;
                }
                entry.info.fg_job = job.is_some();
                looks.push(Look {
                    project,
                    tab: entry.info.id.clone(),
                    job,
                    running: entry.info.running,
                    by_names: entry.info.fg_unread >= UNREAD_LOOKS,
                });
            }
        }
        // With no loop to wake (the test harness) they are taken here.
        if self.runtime.pane_wake_tx.is_some() && !looks.is_empty() {
            self.runtime.shell_looks.out = true;
            spawn_worker(
                self.runtime
                    .shell_looks
                    .landed
                    .sender(self.runtime.pane_wake_tx.clone(), Wake::ShellAgents),
                move || looks.into_iter().map(Look::take).collect(),
                // Each tab's next output has it looked at again.
                |_| Vec::new(),
            );
        } else {
            let looked = looks.into_iter().map(Look::take).collect();
            changed |= self.apply_looks(vec![looked], now);
        }
        self.arm_next_look(now, ctx);
        changed
    }

    /// Wake for the next look, but not for one that waits on a worker.
    fn arm_next_look(&mut self, now: Instant, ctx: &mut RunCtx) {
        let out = self.runtime.shell_looks.out;
        let next = (self.runtime.every_tab_set_mut())
            .flat_map(|(_, tabs)| tabs.tabs_mut())
            .filter_map(|entry| entry.info.fg_check_due)
            .filter(|due| !out || *due > now)
            .min();
        match next {
            Some(at) => ctx.scheduler.arm(Deadline::ShellAgentLook, at),
            None => ctx.scheduler.disarm(Deadline::ShellAgentLook),
        }
    }

    /// Apply what each batch saw to the tabs it looked at, in their projects.
    /// Whether any changed.
    fn apply_looks(&mut self, landed: Vec<Vec<Looked>>, now: Instant) -> bool {
        let mut changed = false;
        for looked in landed.into_iter().flatten() {
            changed |= self
                .land_in(looked.project, |app| app.apply_look(&looked, now))
                .unwrap_or(false);
        }
        changed
    }

    fn apply_look(&mut self, looked: &Looked, now: Instant) -> bool {
        let tabs = self.runtime.project_mut().pane_tabs.as_mut();
        let Some((idx, entry)) = tabs.and_then(|tabs| {
            let mut entries = tabs.tabs_mut().iter_mut().enumerate();
            entries.find(|(_, entry)| entry.info.id == looked.tab)
        }) else {
            return false;
        };
        if looked.unread {
            // The program may write nothing more.
            entry.info.fg_unread += 1;
            schedule_look(&mut entry.info, now);
        } else {
            entry.info.fg_unread = 0;
            entry.info.size_kept = false;
        }
        self.apply_shell_agent_change(idx, looked.change)
    }

    pub(super) fn apply_shell_agent_change(&mut self, idx: usize, change: Change) -> bool {
        let Some(info) = self
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .and_then(|tabs| tabs.tabs_mut().get_mut(idx))
            .map(|entry| &mut entry.info)
        else {
            return false;
        };
        match change {
            Change::Unchanged => false,
            Change::Backgrounded | Change::Foregrounded => {
                if let Some(running) = info.running.as_mut() {
                    running.backgrounded = change == Change::Backgrounded;
                }
                true
            }
            Change::ToldNoDaemon => {
                if let Some(running) = info.running.as_mut() {
                    running.on_shared_daemon = false;
                }
                true
            }
            Change::Exited => {
                forget_agent(info);
                info.running = None;
                let id = info.id.clone();
                self.state.codex_recovery.remove(&id);
                true
            }
            Change::Started(running) => {
                forget_agent(info);
                info.running = Some(running);
                // Until the look below lands.
                info.status_hooks_at_spawn = false;
                let id = info.id.clone();
                self.state.codex_recovery.remove(&id);
                // As a launched agent tab does: ask once for the agent.
                self.wiring_of_found(id, running);
                true
            }
        }
    }
}

/// Programs that run a script named for what it does: `node …/codex.js` is
/// codex, though the process is node.
const INTERPRETERS: &[&str] = &[
    "node", "bun", "deno", "python", "python3", "ruby", "perl", "sh", "bash", "zsh", "dash",
];

/// The names a group member answers to: its argv[0] and kernel name, and for
/// an interpreter the script it runs, without its extension.
fn member_names(member: &crate::proc_group::Member) -> Vec<String> {
    let base = |s: &str| {
        std::path::Path::new(s)
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned())
    };
    let mut names = vec![base(&member.comm)];
    if let Some(argv0) = member.argv.first() {
        let program = base(argv0);
        if INTERPRETERS.contains(&program.as_str())
            && let Some(script) = member.argv.get(1).filter(|a| !a.starts_with('-'))
        {
            let script = base(script);
            let stem = script.split('.').next().unwrap_or(&script).to_string();
            names.push(stem);
        }
        names.push(program);
    }
    names
}

/// Which member of a foreground group is a known agent, and which agent. When
/// several are (an agent running another as a tool), the earliest started is
/// the one the user ran. Printed text plays no part: only what the processes are.
pub(super) fn identify(
    members: &[crate::proc_group::Member],
) -> Option<(
    crate::state::sessions::AgentKind,
    &crate::proc_group::Member,
)> {
    members
        .iter()
        .filter_map(|member| {
            let names = member_names(member);
            crate::agent::REGISTRY
                .iter()
                .find(|profile| names.iter().any(|name| name == profile.binary()))
                .map(|profile| (profile.kind(), member))
        })
        .min_by_key(|(_, member)| (member.started_epoch_secs, member.pid))
}

/// What a foreground group holds, once the argvs that say so have been read. A
/// process mid-`exec` has its new name and an empty argv (#1733): one started
/// no later than the agent found, or with none found, may be the tab's agent.
pub(super) fn seen(members: &[crate::proc_group::Member]) -> Seen {
    let age = |m: &crate::proc_group::Member| (m.started_epoch_secs, m.pid);
    let unread = members.iter().filter(|m| m.argv.is_empty()).map(age).min();
    let agent = identify(members).map(|(_, member)| age(member));
    if unread.is_some_and(|unread| agent.is_none_or(|agent| unread <= agent)) {
        return Seen::Unread;
    }
    seen_by_names(members)
}

/// What a foreground group holds as far as it reads: the agent `identify`
/// finds, and for codex whether it was started without `--no-daemon`, which
/// an empty argv doesn't rule out.
fn seen_by_names(members: &[crate::proc_group::Member]) -> Seen {
    identify(members).map_or(Seen::Shell, |(kind, member)| Seen::Agent {
        kind,
        pid: member.pid,
        started_epoch_secs: member.started_epoch_secs,
        on_shared_daemon: kind == crate::state::sessions::AgentKind::Codex
            && crate::agent::codex_may_use_daemon(&member.argv),
    })
}

/// What a shell tab's foreground holds when it is looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// The shell itself, or a program that isn't an agent.
    Shell,
    /// A program whose argv reads empty, which may be the agent: nothing yet.
    Unread,
    Agent {
        kind: crate::state::sessions::AgentKind,
        pid: u32,
        started_epoch_secs: u64,
        on_shared_daemon: bool,
    },
}

/// How a shell tab's agent changed between two looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Unchanged,
    /// A new agent is in the foreground, replacing any earlier one.
    Started(crate::pane::RunningAgent),
    /// The agent is gone.
    Exited,
    /// The agent left the foreground without exiting (`^Z`, `bg`).
    Backgrounded,
    /// A backgrounded agent is back (`fg`).
    Foregrounded,
    /// A codex known by its name alone was started with `--no-daemon`.
    ToldNoDaemon,
}

/// `prev` is the agent last seen, `seen` what the foreground holds now, and
/// `prev_alive` whether `prev`'s process still exists: an agent that left the
/// foreground and still exists was backgrounded, not exited.
pub(super) const fn transition(
    prev: Option<crate::pane::RunningAgent>,
    seen: Seen,
    prev_alive: bool,
) -> Change {
    match (prev, seen) {
        (None, Seen::Shell) | (_, Seen::Unread) => Change::Unchanged,
        (
            Some(prev),
            Seen::Agent {
                pid,
                on_shared_daemon,
                ..
            },
        ) if prev.pid == pid => {
            if prev.backgrounded {
                Change::Foregrounded
            } else if prev.on_shared_daemon && !on_shared_daemon {
                Change::ToldNoDaemon
            } else {
                Change::Unchanged
            }
        }
        (
            _,
            Seen::Agent {
                kind,
                pid,
                started_epoch_secs,
                on_shared_daemon,
            },
        ) => Change::Started(crate::pane::RunningAgent {
            kind,
            pid,
            started_epoch_secs,
            backgrounded: false,
            on_shared_daemon,
        }),
        (Some(prev), Seen::Shell) if prev_alive => {
            if prev.backgrounded {
                Change::Unchanged
            } else {
                Change::Backgrounded
            }
        }
        (Some(_), Seen::Shell) => Change::Exited,
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Seen, forget_agent, identify, transition};
    use crate::pane::RunningAgent;
    use crate::proc_group::Member;
    use crate::state::sessions::AgentKind;

    fn member(pid: u32, comm: &str, argv: &[&str], started: u64) -> Member {
        Member {
            pid,
            comm: comm.into(),
            argv: argv.iter().map(|a| (*a).to_string()).collect(),
            started_epoch_secs: started,
        }
    }

    /// An agent that leaves a shell tab leaves no unseen done on it: the tab
    /// is a shell again and has no dot to show one, and its `+` says the rest.
    /// Nor is the next agent put off as this one was.
    #[test]
    fn a_departed_agent_leaves_no_unseen_done() {
        use crate::pane::tabs::TabInfo;
        let mut info = TabInfo::new("zsh", "/tmp");
        info.unseen_done = Some(std::time::Instant::now());
        info.later.put_off();
        forget_agent(&mut info);
        assert_eq!(info.unseen_done, None);
        assert!(!info.later.is_put_off());
    }

    /// An agent that leaves a shell tab takes its turn with it: a wait it held
    /// would otherwise take over at the next agent's first turn end.
    #[test]
    fn a_departed_agent_leaves_no_open_turn_or_held_wait_behind() {
        use crate::pane::{AgentActivity, ReportedStatus, tabs::TabInfo};
        let now = std::time::Instant::now();
        let mut info = TabInfo::new("zsh", "/tmp");
        info.turn_open = true;
        info.held_waiting = Some(ReportedStatus::new(
            AgentActivity::Waiting,
            now,
            now + std::time::Duration::from_secs(60),
        ));
        super::forget_agent(&mut info);
        assert!(!info.turn_open);
        assert!(info.held_waiting.is_none());
    }

    #[test]
    fn an_agent_is_known_by_its_argv0_or_its_kernel_name() {
        let by_argv0 = [member(10, "2.1.285", &["claude"], 1)];
        assert_eq!(
            identify(&by_argv0).map(|(k, m)| (k, m.pid)),
            Some((AgentKind::Claude, 10))
        );
        let by_comm = [member(
            11,
            "agy",
            &["/Users/x/.local/bin/agy", "-m", "y"],
            1,
        )];
        assert_eq!(identify(&by_comm).map(|(k, _)| k), Some(AgentKind::Agy));
    }

    /// The npm shim's leader is node; its script, and the native child it
    /// starts, are codex. Either is enough.
    #[test]
    fn a_shimmed_agent_is_known_through_its_interpreter() {
        let leader_only = [member(
            20,
            "node",
            &["node", "/usr/lib/node_modules/@openai/codex/bin/codex.js"],
            5,
        )];
        assert_eq!(
            identify(&leader_only).map(|(k, _)| k),
            Some(AgentKind::Codex)
        );
        let wrapped = [
            member(20, "sh", &["sh", "-c", "sleep 1"], 5),
            member(21, "codex", &["/vendor/bin/codex"], 6),
        ];
        assert_eq!(
            identify(&wrapped).map(|(k, m)| (k, m.pid)),
            Some((AgentKind::Codex, 21))
        );
    }

    /// A shell running a plain command, or a script that isn't an agent, runs
    /// no agent. Names are matched whole: `claude-helper` is not claude.
    #[test]
    fn other_programs_are_not_agents() {
        let plain = [
            member(30, "make", &["make", "test"], 1),
            member(31, "python3", &["python3", "-m", "http.server"], 1),
            member(32, "claude-helper", &["claude-helper"], 1),
        ];
        assert_eq!(identify(&plain), None);
        assert_eq!(identify(&[]), None);
    }

    /// An agent running another as a tool: the outer one, started first, is
    /// the tab's.
    #[test]
    fn the_earliest_started_agent_is_the_tabs() {
        let nested = [
            member(41, "codex", &["codex", "exec", "x"], 200),
            member(40, "claude", &["claude"], 100),
        ];
        assert_eq!(
            identify(&nested).map(|(k, m)| (k, m.pid)),
            Some((AgentKind::Claude, 40))
        );
    }

    /// A group's program caught mid-`exec`, its name there and its argv not
    /// yet, says nothing of what runs: node may be codex's, and codex may have
    /// been told `--no-daemon` (#1733).
    #[test]
    fn a_member_whose_argv_is_unread_settles_nothing() {
        for comm in ["codex", "node"] {
            let unread = super::seen(&[member(9, comm, &[], 1)]);
            assert_eq!(transition(None, unread, false), Change::Unchanged, "{comm}");
            assert_eq!(
                transition(Some(running(7, false)), unread, true),
                Change::Unchanged,
                "{comm}: the agent before it"
            );
        }
        let read = ["node", "/x/codex.js", "--no-daemon"];
        let Change::Started(r) =
            transition(None, super::seen(&[member(9, "node", &read, 1)]), false)
        else {
            panic!("not started");
        };
        assert_eq!((r.kind, r.on_shared_daemon), (AgentKind::Codex, false));
    }

    /// Only a program older than the agent found could be the tab's agent in
    /// its place, so a child the agent is starting holds nothing up.
    #[test]
    fn an_unread_member_younger_than_the_agent_is_no_doubt() {
        let agent = member(40, "claude", &["claude"], 100);
        let group = [member(41, "node", &[], 200), agent.clone()];
        assert!(matches!(super::seen(&group), Seen::Agent { pid: 40, .. }));
        let older = [member(39, "node", &[], 50), agent];
        assert_eq!(
            transition(None, super::seen(&older), false),
            Change::Unchanged
        );
    }

    fn running(pid: u32, backgrounded: bool) -> RunningAgent {
        RunningAgent {
            kind: AgentKind::Claude,
            pid,
            started_epoch_secs: 100,
            backgrounded,
            on_shared_daemon: false,
        }
    }

    fn seen(kind: AgentKind, pid: u32) -> Seen {
        Seen::Agent {
            kind,
            pid,
            started_epoch_secs: 200,
            on_shared_daemon: false,
        }
    }

    #[test]
    fn a_shell_with_no_agent_stays_one() {
        assert_eq!(transition(None, Seen::Shell, false), Change::Unchanged);
    }

    #[test]
    fn an_agent_appearing_in_the_foreground_starts() {
        let Change::Started(r) = transition(None, seen(AgentKind::Codex, 7), false) else {
            panic!("not started");
        };
        assert_eq!(
            (r.kind, r.pid, r.started_epoch_secs, r.backgrounded),
            (AgentKind::Codex, 7, 200, false)
        );
    }

    #[test]
    fn the_same_agent_still_running_is_unchanged() {
        assert_eq!(
            transition(Some(running(7, false)), seen(AgentKind::Claude, 7), true),
            Change::Unchanged
        );
    }

    /// Exit and relaunch between two looks, of the same agent or another: the
    /// new process is a new agent, with none of the old one's session.
    #[test]
    fn a_different_process_is_a_new_agent() {
        let Change::Started(r) =
            transition(Some(running(7, false)), seen(AgentKind::Agy, 8), false)
        else {
            panic!("not replaced");
        };
        assert_eq!((r.kind, r.pid), (AgentKind::Agy, 8));
        let Change::Started(r) =
            transition(Some(running(7, false)), seen(AgentKind::Claude, 9), false)
        else {
            panic!("a relaunched claude is not the old one");
        };
        assert_eq!(r.pid, 9);
    }

    /// The shell has the terminal back. A process that still exists was
    /// stopped or backgrounded; one that doesn't has exited.
    #[test]
    fn leaving_the_foreground_is_an_exit_only_once_the_process_is_gone() {
        assert_eq!(
            transition(Some(running(7, false)), Seen::Shell, true),
            Change::Backgrounded
        );
        assert_eq!(
            transition(Some(running(7, true)), Seen::Shell, true),
            Change::Unchanged
        );
        assert_eq!(
            transition(Some(running(7, false)), Seen::Shell, false),
            Change::Exited
        );
        assert_eq!(
            transition(Some(running(7, true)), Seen::Shell, false),
            Change::Exited
        );
    }

    #[test]
    fn a_backgrounded_agent_brought_back_is_foregrounded() {
        assert_eq!(
            transition(Some(running(7, true)), seen(AgentKind::Claude, 7), true),
            Change::Foregrounded
        );
    }

    /// A codex started without `--no-daemon` may be on the shared daemon,
    /// and the agent it starts carries that; other agents never are.
    #[test]
    fn a_codex_without_no_daemon_is_marked_and_kept_so() {
        let daemon_flag = |members: &[Member]| match super::seen(members) {
            Seen::Agent {
                on_shared_daemon, ..
            } => on_shared_daemon,
            Seen::Shell | Seen::Unread => panic!("no agent"),
        };
        assert!(daemon_flag(&[member(
            1,
            "codex",
            &["codex", "-m", "o3"],
            1
        )]));
        assert!(!daemon_flag(&[member(
            1,
            "codex",
            &["codex", "--no-daemon"],
            1
        )]));
        assert!(!daemon_flag(&[member(1, "claude", &["claude"], 1)]));
        let Change::Started(r) = transition(
            None,
            super::seen(&[member(9, "codex", &["codex"], 1)]),
            false,
        ) else {
            panic!("not started");
        };
        assert!(r.on_shared_daemon);
    }
}
