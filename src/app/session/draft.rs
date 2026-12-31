//! A save in two halves. The [`Draft`] is taken on the loop, and has all that
//! spyc itself knows, at one moment. What only the disk or another process
//! says ([`TabReads`]: which conversation a tab is in and its name, where a
//! shell is now) is read into it by [`Draft::read`], which sorts the columns'
//! picks too: on a worker for the debounced autosave, whose reads and write
//! the loop then never waits for, and in place for a save that is waited for.
//!
//! The reads come after the moment of the draft, so a tab may have closed by
//! then: its shell is saved where it started, as one that has ended is.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::agent::AgentProfile;
use crate::agent::claude_home::Lookup;
use crate::pane::TabInfo;
use crate::pane::jar::remote::FarTab;
use crate::pane::tabs::{AsGiven, TabEntry};
use crate::state::Picks;
use crate::state::sessions::{AgentKind, Manifest, SavedProgramState, SavedProject, SavedTab};

/// Conversations already saved for an earlier tab, by the codex home they live
/// under (see `App::draft_project`).
pub(in crate::app) type ConversationClaims = HashMap<Option<PathBuf>, HashSet<String>>;

/// How much of what a pane printed an agent's exit banner is looked for in.
const BANNER_LINES: usize = 200;

/// A session as a save records it, but for what its tabs' reads say.
pub(super) struct Draft {
    pub(super) manifest: Manifest,
    /// Each project's, in their order.
    pub(super) reads: Vec<ProjectReads>,
}

impl Draft {
    /// [`Manifest::holds_more_than_tasks`], of the save this becomes: its
    /// picks aren't in the manifest yet. The right column's come with a split,
    /// which is more by itself.
    pub(super) fn holds_more_than_tasks(&self) -> bool {
        let mut picks = self.reads.iter().filter_map(|p| p.left_picks.as_ref());
        self.manifest.holds_more_than_tasks() || picks.any(|picks| !picks.is_empty())
    }

    /// Make the reads. They ask the disk and other processes, so off spyc's
    /// first thread where nothing waits for the save.
    pub(super) fn read(self) -> Manifest {
        let Self {
            mut manifest,
            reads,
        } = self;
        let mut claims = ConversationClaims::new();
        for (project, reads) in manifest.projects.iter_mut().zip(reads) {
            reads.read_into(project, &mut claims);
        }
        manifest
    }
}

/// What a save still has to gather for one project.
pub(super) struct ProjectReads {
    /// Its live tabs', in their order.
    pub(super) tabs: Vec<TabReads>,
    /// Each column's picks, to be sorted.
    pub(super) left_picks: Option<Picks>,
    pub(super) right_picks: Option<Picks>,
}

impl ProjectReads {
    /// Fill in `project`: its columns' picks, and its live tabs, given none of
    /// the conversations `claims` holds and claiming theirs. Those a restore
    /// left unopened are saved as they were.
    pub(super) fn read_into(self, project: &mut SavedProject, claims: &mut ConversationClaims) {
        let right = project.vsplit.as_mut().map(|v| &mut v.right_column);
        let columns = [
            (Some(&mut project.left_column), self.left_picks),
            (right, self.right_picks),
        ];
        for (column, picks) in columns {
            if let (Some(Some(column)), Some(picks)) = (column, picks) {
                column.picks = picks.sorted();
            }
        }
        let live = project.tabs.iter_mut().filter(|tab| !tab.unopened);
        for (tab, reads) in live.zip(self.tabs) {
            reads.claim_into(tab, claims);
        }
    }
}

/// Whether no conversation is to be guessed for a tab: one held for its prompt,
/// or brought back ended, runs nothing.
const fn runs_nothing(info: &TabInfo) -> bool {
    info.held_for_its_prompt || info.came_back_ended
}

/// Which conversation a tab's agent is in, still to be asked.
struct Conversation {
    agent: &'static dyn AgentProfile,
    pin: Option<String>,
    runs_nothing: bool,
    cwd: PathBuf,
    since: u64,
    /// The end of what the pane printed, where an agent that has ended names
    /// its conversation.
    printed: Vec<String>,
}

impl Conversation {
    fn of(tab: &TabEntry, printed: Vec<String>) -> Self {
        Self {
            agent: tab.info.agent(),
            pin: tab.info.pinned_session_id().map(str::to_owned),
            runs_nothing: runs_nothing(&tab.info),
            cwd: tab.info.cwd.clone(),
            since: tab.info.agent_epoch_secs(),
            printed,
        }
    }

    fn read(
        &self,
        claimed: &HashSet<String>,
        claude_home: Option<&Path>,
    ) -> (Option<String>, Option<String>) {
        match self
            .pin
            .as_deref()
            .filter(|id| !claimed.contains(*id))
            .and_then(|id| {
                self.agent
                    .validate_live_session_id(&self.cwd, id, claude_home)
            }) {
            Some((id, name)) => (Some(id), name),
            None if self.runs_nothing => (None, None),
            None => self.agent.resolve_resume_target(
                &self.printed,
                &self.cwd,
                self.since,
                claimed,
                claude_home,
            ),
        }
    }
}

/// The conversation a tab is running, and its name, as a save persists it.
///
/// Prefers the tab's PINNED session id — claude's `live_session_id` (set at
/// restore from the exact `/resume <sid>`) or codex's `codex_session_id` (the
/// rollout `codex_pin` claimed for it). That's the conversation this pane is
/// definitively running, so it bypasses the spawn-proximity resolver that
/// crosses panes restored together. Otherwise falls back to the profile
/// resolver, whose exit-banner read finds nothing on a *live* tab, since both
/// agents print their id only on the way out.
///
/// Never returns an id in `claimed`. Two tabs pinned to one conversation would
/// otherwise both save it and both restore into it, which is the collapse this
/// exists to prevent; `^a F` passes the other tabs' ids for the same reason.
/// `claude_home` is where a claude tab's conversations are.
pub(in crate::app) fn tab_conversation(
    tab: &TabEntry,
    claimed: &HashSet<String>,
    claude_home: Option<&Path>,
) -> (Option<String>, Option<String>) {
    Conversation::of(tab, tab.pane.recent_lines(BANNER_LINES)).read(claimed, claude_home)
}

/// What a save asks the disk and other processes of one live tab.
pub(super) struct TabReads {
    /// `None` when the tab was started as another agent than it runs now, or
    /// as a shell that runs one: that conversation isn't the tab's to resume.
    conversation: Option<Conversation>,
    /// What says a claude tab's own Claude home.
    claude_home: Option<Lookup>,
    /// spyc's own, where a claude tab with none of its own keeps its
    /// conversations.
    own_claude_home: Option<PathBuf>,
    /// The shell to ask where it is.
    shell: Option<u32>,
}

impl TabReads {
    /// Fill in `tab`, given none of the conversations `claimed` holds.
    fn read_into(self, tab: &mut SavedTab, claimed: &HashSet<String>) {
        tab.claude_home = self.claude_home.and_then(|lookup| lookup.tab_own());
        if let Some(conversation) = self.conversation {
            let home = tab
                .claude_home
                .as_deref()
                .or(self.own_claude_home.as_deref());
            (tab.agent_session_id, tab.agent_session_name) = conversation.read(claimed, home);
        }
        if let Some(cwd) = self.shell.and_then(crate::proc_cwd::cwd_for_pid) {
            tab.cwd = cwd;
        }
    }

    /// [`Self::read_into`], given none of the conversations `claims` holds for
    /// the tab's codex home, and claiming its own there so no later tab is
    /// given it.
    pub(super) fn claim_into(self, tab: &mut SavedTab, claims: &mut ConversationClaims) {
        let claimed = claims.entry(tab.codex_home.clone()).or_default();
        self.read_into(tab, claimed);
        if let Some(ref id) = tab.agent_session_id {
            claimed.insert(id.clone());
        }
    }
}

/// The tabs drafted before one: whether any may be given its conversation
/// first, which leaves its pane's last words to say which is its own.
#[derive(Default)]
pub(super) struct Earlier {
    pins: HashSet<String>,
    /// One is unpinned, so any conversation may be its.
    guesses: bool,
}

impl Earlier {
    /// Whether the save of the tab `info` may look at what its pane printed.
    /// Reading it takes the pane's lock and its last lines, so a tab whose pin
    /// decides, as nearly every agent's does, is spared it.
    fn leaves_a_doubt(&mut self, info: &TabInfo) -> bool {
        if info.agent().kind() == AgentKind::Other {
            return false;
        }
        match info.pinned_session_id() {
            Some(pin) => !self.pins.insert(pin.to_owned()) || self.guesses,
            None if runs_nothing(info) => false,
            None => {
                self.guesses = true;
                true
            }
        }
    }
}

/// `t` as a save records it, and what is still to be read of it: its
/// conversation and the command a restore rebuilds from. `own_claude_home` is
/// spyc's own.
pub(super) fn draft_tab(
    t: &TabEntry,
    own_claude_home: Option<&Path>,
    earlier: &mut Earlier,
) -> (SavedTab, TabReads) {
    // A shell tab running an agent is saved as its shell:
    // restore relaunches the command, and the agent's
    // conversation isn't the shell's to resume.
    let profile = t.info.launched_agent();
    let kind = profile.kind();
    let reads = TabReads {
        conversation: (kind == t.info.agent().kind()).then(|| {
            let doubt = earlier.leaves_a_doubt(&t.info);
            let printed = doubt.then(|| t.pane.recent_lines(BANNER_LINES));
            Conversation::of(t, printed.unwrap_or_default())
        }),
        // Read only for claude, the one agent that files under it.
        claude_home: (kind == AgentKind::Claude)
            .then(|| crate::app::claude_home::lookup_for(t, None)),
        own_claude_home: own_claude_home.map(Path::to_path_buf),
        // A shell reopens where it is now; an agent finds its
        // conversation by the directory it started in.
        shell: (kind == AgentKind::Other)
            .then(|| t.pane.process_id())
            .flatten(),
    };
    // The sid lives in agent_session_id; baking
    // --resume / `resume` into `command` would survive
    // past a resolver miss and pollute the next restore.
    // A wrapper's command is never edited (#610), nor is a held tab's, which
    // `^a R` starts as saved (#1848).
    let saved_command = if t.info.wraps_agent() || t.info.copy_of.is_some() {
        t.info.command.clone()
    } else {
        profile.command_without_resume(&t.info.command)
    };
    let ended = t.pane.host.saw_program_end();
    let (program_state, remote) = match &t.info.far {
        Some(far) if ended => {
            let (state, remote) = far.saved_ended();
            (state, Some(remote))
        }
        far => (t.pane.program_state(), far.as_ref().map(FarTab::saved)),
    };
    // `ended` is also what a tab is saved whose start ran nothing: that one
    // names nothing that ran (`SavedTab::says_it_ran`, #2788).
    let ran = ended
        || program_state != SavedProgramState::Ended
        || t.pane.host.forget.took_back_in_vain()
        || t.pane.host.forget.takes_back_an_end();
    let tab = SavedTab {
        command: saved_command,
        // Strip any `[exited N]` suffix — that's
        // runtime display state for a tab whose
        // child has died, not persistent identity.
        // Without this, restoring a session that
        // saw a tab exit at any point shows the
        // freshly-respawned process tagged with
        // a stale "exited" suffix.
        label: crate::pane::tabs::strip_exit_suffix(t.info.label.as_given(AsGiven::SessionSave)),
        cwd: t.info.cwd.clone(),
        agent_kind: kind,
        agent_session_id: None,
        agent_session_name: None,
        codex_home: t.info.codex_home.clone(),
        codex_home_unresolved: kind == AgentKind::Codex && t.info.codex_home.is_none(),
        claude_home: None,
        claim_owner: t.info.claim_owner.clone(),
        pane_id: t.info.id.clone(),
        agent_hint: t.info.agent_hint,
        unopened: false,
        jar_socket: listed_jar(t).map(Path::to_path_buf),
        live: None,
        jar_process: (t.pane.host.jar_facts().process)
            .or_else(|| t.pane.host.forget.left_to_end()?.jar)
            .filter(|_| ran),
        jar_program: t.pane.saved_program().filter(|_| ran),
        program_state,
        // SPYC-TRAP(remote-never-local): whatever its pane shows.
        copy_of: crate::app::remote_tabs::saved_copy_of(&t.info),
        built_by_spyc: t.info.built_by_spyc,
        remote,
        vim: None,
    };
    (tab, reads)
}

/// `t` as a save records it, given none of the conversations `claims` holds for
/// its codex home and claiming its own there. `^a R` reads a tab the same way,
/// so a restart resumes what a restore would.
pub(in crate::app) fn claimed_saved_tab(
    t: &TabEntry,
    claims: &mut ConversationClaims,
    own_claude_home: Option<&Path>,
) -> SavedTab {
    // `claims` may hold any conversation, this tab's pin among them.
    let mut earlier = Earlier {
        guesses: true,
        ..Earlier::default()
    };
    let (mut tab, reads) = draft_tab(t, own_claude_home, &mut earlier);
    reads.claim_into(&mut tab, claims);
    tab
}

/// The jar a save lists for tab `t`: the one its program runs in, or, while
/// a start that made the tab forget its program is under way, the jar that
/// start asked for. `spyc/holds` answers from the same, so a jar a save of
/// this spyc's lists is one this spyc says it holds (#2387).
pub(in crate::app) fn listed_jar(t: &TabEntry) -> Option<&Path> {
    t.pane
        .jar_socket()
        .or_else(|| t.pane.host.forget.kept_jar())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What each pane printed is read only where a pin doesn't decide: the
    /// read walks the pane's scrollback, on the loop.
    #[test]
    fn only_a_tab_whose_pin_may_be_anothers_is_asked_what_it_printed() {
        let tab = |command: &str, pin: Option<&str>| {
            let mut info = TabInfo::new(command, "/tmp");
            info.live_session_id = pin.map(str::to_owned);
            info
        };
        let mut earlier = Earlier::default();
        let doubts = [
            tab("sh", None),
            tab("claude", Some("a")),
            tab("claude", Some("b")),
            tab("claude", Some("a")),
            tab("claude", None),
            tab("claude", Some("c")),
        ]
        .map(|info| earlier.leaves_a_doubt(&info));
        assert_eq!(doubts, [false, false, false, true, true, true]);
    }

    /// A tab a restore left unopened has no reads: each of the others' still
    /// goes to its own tab.
    #[test]
    fn an_unopened_tab_takes_no_other_tabs_reads() {
        let gone = Path::new("/gone");
        let tab = |id| crate::state::sessions::elsewhere::tab("sh", gone, id, gone);
        let mut unopened = tab("pane-0");
        unopened.unopened = true;
        let tabs = vec![unopened, tab("pane-1")];
        let mut saved = Manifest::one_project(1, 1, "S", gone.to_path_buf(), tabs);
        let reads = ProjectReads {
            tabs: vec![TabReads {
                conversation: None,
                claude_home: None,
                own_claude_home: None,
                shell: Some(std::process::id()),
            }],
            left_picks: None,
            right_picks: None,
        };
        reads.read_into(&mut saved.projects[0], &mut ConversationClaims::new());
        let here = std::env::current_dir().unwrap();
        let cwds = saved.projects[0].tabs.iter().map(|tab| tab.cwd.as_path());
        assert_eq!(cwds.collect::<Vec<_>>(), [gone, here.as_path()]);
    }
}
