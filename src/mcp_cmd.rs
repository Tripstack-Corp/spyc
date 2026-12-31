//! Shared types for the MCP command channel.
//!
//! The MCP socket server runs on background threads. Writable actions
//! (navigate, filter, pick) must execute on the main thread which owns
//! `AppState`. These types bridge the two via `std::sync::mpsc`.
//!
//! Each request bundles a one-shot reply sender so the MCP thread can
//! block until the main loop processes the command.

/// Maximum non-blocked report lifetime; blocked still requires explicit recovery.
pub const MAX_REPORT_TTL_MS: u64 = 300_000;
/// `waiting`'s default and maximum lifetime: a CI run outlasts five minutes, and
/// the agent re-reports each time its work wakes it.
pub const MAX_WAITING_TTL_MS: u64 = 3_600_000;
/// Cap on a report's note, in columns.
pub const REPORT_NOTE_CHARS: usize = 80;
/// How long `get_pane_info` waits for its tabs' jars and processes to answer
/// before it says a foreground isn't known yet. Under the socket's wait for the
/// loop's reply, so the answer always arrives.
pub const PANE_INFO_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The state a `report_status` of `status` applies as (#1449): `status`
/// itself when this spyc knows it, Codex's question signals included, and
/// `working`, the nearest known state, for a name it doesn't, which a status
/// hook of a later install may send a spyc that predates it. `None` for an
/// empty name and for `unknown`, a dot state no report sets. The socket and
/// the loop both read a report through this, so neither refuses what the
/// other would apply.
pub fn applied_status(status: &str) -> Option<&str> {
    use crate::agent::codex_recovery::{QUESTION_END, QUESTION_START};
    use crate::pane::AgentActivity;
    if status.is_empty() || status == AgentActivity::Unknown.name() {
        None
    } else if AgentActivity::reportable(status).is_some()
        || matches!(status, QUESTION_START | QUESTION_END)
    {
        Some(status)
    } else {
        Some(AgentActivity::Working.name())
    }
}

/// A report's note as spyc keeps and draws it: cleaned by the one cleaner,
/// [`spyc_jar::clean::shown`], in at most [`REPORT_NOTE_CHARS`] columns.
/// `None` when nothing is left.
pub fn report_note(raw: &str) -> Option<String> {
    let note = spyc_jar::clean::shown(raw, REPORT_NOTE_CHARS);
    (!note.is_empty()).then_some(note)
}

use std::sync::mpsc;

/// An archive with unwritten changes, and which they were when they were
/// looked at: `state` is another once anything more is changed, so a yes to a
/// question that named these lets go no later one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnwrittenArchive {
    pub path: String,
    pub state: String,
}

/// What a session's spyc says a shutdown would end (`spyc/unwritten`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WouldEnd {
    pub archives: Vec<UnwrittenArchive>,
    /// What isn't finished, each in the words `:q` asks in: file work or a Lua
    /// script under way, an open editor. `None` from a spyc that doesn't say.
    pub unfinished: Option<Vec<String>>,
}

/// A request sent from an MCP server thread to the main event loop.
#[derive(Debug)]
pub struct McpRequest {
    pub command: McpCommand,
    pub reply: mpsc::Sender<McpResponse>,
    /// The project of the connection that sent it, from its binding (#99);
    /// `None` from a connection bound to none. It says who is asking, not what
    /// to do, so it rides here rather than on each command.
    pub project: Option<crate::project_id::ProjectId>,
    /// The tab of the agent that sent it, and its connection's number: who
    /// the event log says asked.
    pub pane_id: Option<String>,
    pub conn: Option<u64>,
}

/// Where the write of `spyc/release`'s answer stands (#1947). The socket
/// thread begins it and the end of the loop's wait cancels it under one
/// lock, so one of the two wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writing {
    NotBegun,
    Begun,
    Cancelled,
}

/// What a [`ReleaseAnswer`] and its [`ReleaseWriter`] share.
#[derive(Debug)]
struct Shared {
    writing: std::sync::Mutex<Writing>,
    /// The asking connection, closed by a cancel and by a write that fails:
    /// the spyc that asked then reads the end of it, never part of an answer.
    conn: Option<std::os::unix::net::UnixStream>,
}

impl Shared {
    fn writing(&self) -> std::sync::MutexGuard<'_, Writing> {
        self.writing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn close(&self) {
        if let Some(conn) = &self.conn {
            let _ = conn.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// What the socket thread hands the loop with `spyc/release` (#1943): its
/// word on writing the loop's answer to the spyc that asked.
#[derive(Debug)]
pub struct ReleaseAnswer {
    /// `Ok` once the answer is written; why not otherwise. Nothing comes
    /// when the thread ends without a word.
    written: mpsc::Receiver<Result<(), String>>,
    shared: std::sync::Arc<Shared>,
    /// A word [`Self::gave_up`] read before the loop waited for it.
    early: Option<Result<(), String>>,
}

/// The socket thread's half of a [`ReleaseAnswer`]: it begins the write of
/// the answer, and gives its word on how it went.
#[derive(Debug)]
pub struct ReleaseWriter {
    said: mpsc::Sender<Result<(), String>>,
    shared: std::sync::Arc<Shared>,
}

impl ReleaseWriter {
    /// Begin the write of the answer: `false`, with nothing to write, when
    /// the loop's wait has ended first and cancelled it.
    pub fn begin(&self) -> bool {
        let mut writing = self.shared.writing();
        if *writing == Writing::Cancelled {
            return false;
        }
        *writing = Writing::Begun;
        true
    }

    /// A write that began has failed, perhaps part-way: close the asking
    /// connection, so the spyc that asked takes nothing from what arrived.
    pub fn failed(&self) {
        self.shared.close();
    }

    /// Give the loop its word: `Ok` when the answer was written.
    pub fn say(self, word: Result<(), String>) {
        let _ = self.said.send(word);
    }
}

/// How long the loop waits for [`ReleaseAnswer`]'s word before it says it
/// waits.
const ANSWER_WRITTEN_SAY: std::time::Duration = std::time::Duration::from_millis(250);

impl ReleaseAnswer {
    /// One for the connection `conn`, and the writer its socket thread
    /// begins the write with and gives its word on.
    pub fn new(conn: Option<std::os::unix::net::UnixStream>) -> (ReleaseWriter, Self) {
        let (said, written) = mpsc::channel();
        let shared = std::sync::Arc::new(Shared {
            writing: std::sync::Mutex::new(Writing::NotBegun),
            conn,
        });
        let writer = ReleaseWriter {
            said,
            shared: shared.clone(),
        };
        let early = None;
        (
            writer,
            Self {
                written,
                shared,
                early,
            },
        )
    }

    /// One whose answer has been written, for a test that drives the loop
    /// without a socket.
    #[cfg(test)]
    pub fn written() -> Self {
        let (writer, answer) = Self::new(None);
        assert!(writer.begin());
        writer.say(Ok(()));
        answer
    }

    /// Wait up to `cap` for the word that the answer was written: `Ok` with
    /// it, why not otherwise. Past a moment it says on `say` that it waits.
    /// At `cap` it cancels a write that hasn't begun (#1947); one that has
    /// decides, and the wait goes on for its word. No clock of the loop's
    /// bounds that: the socket's 20 s write timeout bounds each write call
    /// that makes no progress, not the whole write. A clock bounds the wait
    /// but never says the answer went, or that it didn't.
    pub fn written_within(
        &self,
        cap: std::time::Duration,
        say: &mut dyn std::io::Write,
    ) -> Result<(), String> {
        use mpsc::RecvTimeoutError::{Disconnected, Timeout};
        if let Some(word) = &self.early {
            return word.clone();
        }
        let first = cap.min(ANSWER_WRITTEN_SAY);
        let word = match self.written.recv_timeout(first) {
            Err(Timeout) if cap > first => {
                let _ = writeln!(
                    say,
                    "spyc: waiting for its answer to spyc/release to be sent…"
                );
                self.written.recv_timeout(cap.saturating_sub(first))
            }
            word => word,
        };
        let word = match word {
            Err(Timeout) if self.cancel() => {
                return Err(format!("its write hadn't begun within {cap:?}"));
            }
            Err(Timeout) => {
                let _ = writeln!(
                    say,
                    "spyc: its answer to spyc/release was being written when its wait \
                     ended: the write decides…"
                );
                self.written.recv().map_err(|_| Disconnected)
            }
            word => word,
        };
        match word {
            Ok(written) => written,
            Err(Timeout | Disconnected) => Err("the socket thread ended without a word".into()),
        }
    }

    /// Cancel a write that hasn't begun, under the lock that begins it, then
    /// close the asking connection: `false`, with nothing done, when it has
    /// begun.
    fn cancel(&self) -> bool {
        let mut writing = self.shared.writing();
        if *writing == Writing::Begun {
            return false;
        }
        *writing = Writing::Cancelled;
        drop(writing);
        self.shared.close();
        true
    }

    /// Why no answer can reach the spyc that asked any more, when its socket
    /// thread has already given up: it wrote an error in the answer's place
    /// (it stopped waiting for the loop), or ended without a word. `None`
    /// while it waits for the loop's answer.
    pub fn gave_up(&mut self) -> Option<String> {
        match self.written.try_recv() {
            Ok(Ok(())) => {
                self.early = Some(Ok(()));
                None
            }
            Ok(Err(why)) => Some(why),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some("the socket thread ended without a word".into())
            }
        }
    }
}

/// Commands that Claude can send to mutate the TUI workspace.
#[derive(Debug)]
pub enum McpCommand {
    /// Navigate to a directory or file (file → parent dir + cursor focus).
    NavigateTo { path: String },
    /// Set or clear the limit filter. `None` or empty clears.
    SetFilter { pattern: Option<String> },
    /// Pick files matching glob patterns (additive to existing picks).
    PickFiles { patterns: Vec<String> },
    /// Clear all picks.
    ClearPicks,
    /// Create a git worktree for `branch` (existing branch, else a new one).
    /// `base` overrides the start point for a NEW branch (`None` → the default
    /// branch of the repo it lands in, the POLA default). `open` also opens it
    /// in column `b` (the create→work flow in one call). Replies with the new
    /// worktree's path. The repo is the agent's project's; `pane_id` (the
    /// calling agent's own tab) and then `cwd` (the cwd its proxy named at
    /// `initialize`) are where it is found for a project outside any repo.
    CreateWorktree {
        branch: String,
        base: Option<String>,
        open: bool,
        pane_id: Option<String>,
        cwd: Option<std::path::PathBuf>,
    },
    /// Tear down a worktree by path (the path `CreateWorktree` returned).
    /// Refuses a dirty/locked worktree or one a column is currently in; the
    /// branch ref is left intact. The teardown half of the skill flow.
    RemoveWorktree { path: String },
    /// Clean out a worktree: archive its untracked files into the graveyard
    /// (under `<worktree>-<timestamp>`), then remove it. Refuses if a column is
    /// in it or there are uncommitted changes to *tracked* files. Like
    /// `RemoveWorktree` but doesn't choke on untracked junk — it preserves it.
    CleanWorktree { path: String },
    /// Open the second commander (column `b`) at `path` — typically the worktree
    /// `CreateWorktree` returned — so a skill can work in it while `a` stays put.
    /// Re-targets `b` if it's already open. The "work in it in b" step.
    OpenWorktree { path: String },
    /// Agent self-reports its activity for the per-tab dot. `status` is an
    /// activity name or a correlated Codex question signal. Targeting, in
    /// priority order: `pane_id` (the stable `SPYC_PANE_ID` uuid — what the
    /// auto-hook sends, and the only target the socket thread sends for a
    /// connection bound to a tab, which acts for that tab alone), else `pane`
    /// (a 1-based divider `[N]`), else the focused tab. `ttl_ms` overrides the
    /// backstop expiry. Overrides output timing.
    ReportStatus {
        pane_id: Option<String>,
        pane: Option<usize>,
        status: String,
        ttl_ms: Option<u64>,
        /// Already normalized by [`report_note`].
        note: Option<String>,
        /// The agent's live session UUID, piggybacked from the status hook's
        /// stdin (Claude includes `session_id` in every hook payload). `Some`
        /// only on hook-driven reports; a direct agent `report_status` call (or
        /// the Lua binding) omits it, and the socket thread drops it from a
        /// connection bound to a tab. Lets `save_session` prefer the *live*
        /// conversation over the spawn-proximity resolver.
        session_id: Option<String>,
        /// The Claude Code home the status hook ran in, its absolute
        /// `CLAUDE_CONFIG_DIR`, sent beside `session_id`: where a Claude tab's
        /// conversations are filed (#917). A direct agent call omits it.
        claude_home: Option<std::path::PathBuf>,
        /// Which credential that claude sends its requests with, as its hook
        /// decided in claude's environment. A direct agent call omits it.
        claude_credential: Option<crate::agent::claude_credential::Credential>,
        hook_event: Option<crate::agent::status_hook::StatusHookEvent>,
    },
    /// `post_to_board` (#817): a post for the project's board from the agent
    /// in the tab `pane_id`, the connection's own and never one the call named.
    /// `text` and `body`, empty without one, are cleaned already
    /// (`board_posts::line` and `body`). `answers` is a post's number, which may
    /// be on no board.
    PostToBoard {
        pane_id: String,
        kind: crate::agent::board_posts::Kind,
        text: String,
        body: String,
        answers: Option<u64>,
    },
    /// `read_board` (#817): what the agent in the tab `pane_id`, the connection's
    /// own as for a post, wants of its project's board.
    ReadBoard {
        pane_id: String,
        asked: crate::agent::board_reads::Asked,
    },
    /// Merge/scope coordination (`docs/archive/AGENT_AWARENESS_PLAN.md`): declare
    /// the scope this agent is about to touch. Same targeting priority as
    /// `ReportStatus` (`pane_id` → `pane` → focused) — that tab's stable
    /// `claim_owner` key becomes the claim's `owner`. `intent` is
    /// `editing`/`merging`; only `merging` claims block a `wait_for_scope_clear`.
    /// Returns the new claim's id.
    RegisterScope {
        pane_id: Option<String>,
        pane: Option<usize>,
        paths: Vec<String>,
        intent: String,
        pr: Option<String>,
        note: Option<String>,
    },
    /// The full scope registry as JSON — what an agent checks before merging,
    /// and what the orchestration screen renders.
    ListScopes,
    /// Drop a claim by id (no ownership check — advisory tooling; a lead agent
    /// or the user may clean up a stale claim on someone else's behalf). No-op
    /// (not an error) if `id` doesn't match any live claim.
    ReleaseScope { id: u64 },
    /// `get_pane_info` (#2244): what a tab of the caller's project runs, as
    /// `:pane-info` shows it. The caller's own tab (the request's `pane_id`)
    /// when this names none and `all` is false; the tab `pane_id` names; or
    /// every tab of the project with `all`. Answered off the loop, once the
    /// jars have answered or a bound has passed.
    GetPaneInfo { pane_id: Option<String>, all: bool },
    /// Block until no *other* owner's `Merging` claim overlaps `paths`, or
    /// `timeout_ms` elapses. Same targeting as `RegisterScope` (`pane_id` →
    /// `pane` → focused) resolves the caller's owner key so its own claims never
    /// block it. This request does NOT reply inline — the loop parks its reply
    /// sender (`Runtime::scope_waiters`) and fires it from `settle_scope_waiters`
    /// once the conflict clears or the deadline passes.
    WaitForScopeClear {
        pane_id: Option<String>,
        pane: Option<usize>,
        paths: Vec<String>,
        timeout_ms: u64,
        /// Its number, by which [`Self::WaitEnded`] ends it; `None` from a
        /// door for an agent on another host.
        call: Option<u64>,
    },
    /// The waiting call numbered `call` ended with no answer: its agent
    /// cancelled it, or its connection closed. The loop drops it from its list.
    /// The reply is ignored.
    WaitEnded { call: u64 },
    /// Bind a connection, once, at the `initialize` that names its pane or cwd
    /// (#99): to the live tab carrying `pane_id`, in whichever project holds
    /// it; else to the open project whose root holds `cwd`; else to the active
    /// project. Replies JSON `{pane, owner, project, context_file}`: whether the
    /// pane bound, what its claims are held by, the project's id, and the
    /// context file its reads answer from.
    Bind {
        pane_id: Option<String>,
        cwd: Option<std::path::PathBuf>,
    },
    /// What `get_spyc_context` adds for a bound connection, as JSON: `project`
    /// (its id, label, home, and whether it is the one the user is in) and,
    /// while the tab carrying `pane_id` is live, `pane` (its id, 1-based index,
    /// label, live cwd, worktree root and branch). Asked on every call, since
    /// the tab can close or move under it.
    CallerContext {
        pane_id: Option<String>,
        project: crate::project_id::ProjectId,
    },
    /// An older spyc, one that still pins its own socket in the agents' MCP
    /// entry, rewrote this directory's entry and said so (`spyc/disconnected`).
    /// Nothing this version sends; the TUI tells the user who owns the entry.
    Disconnected { new_pid: u32 },
    /// `spyc attach` from a newer install asks this spyc to `:upgrade`
    /// (`spyc/upgrade`): answered `{"upgrading": true}` once what an upgrade
    /// needs is there and it is under way, else an error naming what's
    /// missing. `ask` numbers it, for [`Self::UpgradeAnswered`].
    Upgrade { ask: u64 },
    /// The socket thread's write of the answer to the `Upgrade` `ask` has
    /// ended, `unwritten` saying why when it failed: spyc replaces itself no
    /// sooner (#2697). Fire-and-forget.
    UpgradeAnswered { ask: u64, unwritten: Option<String> },
    /// `spyc shutdown` asked this spyc to save its session and quit, ending
    /// its tabs (`spyc/shutdown`). `drop` is the archives, as
    /// `UnwrittenArchives` named them, whose unwritten changes its user let
    /// go; any other's, and those of one changed since, are kept. Sent once
    /// its answer was written, or, as `unanswered` says, couldn't be (#2697).
    /// Fire-and-forget.
    Shutdown {
        drop: Vec<UnwrittenArchive>,
        unanswered: Option<String>,
    },
    /// `spyc shutdown` asks which archives have unwritten changes and what isn't
    /// finished, for its question to name (`spyc/unwritten`): `{"archives":
    /// [{"path": …, "state": …}, …], "unfinished": ["…", …]}` ([`WouldEnd`]).
    UnwrittenArchives,
    /// `spyc attach -d` asks this spyc, in no session jar, to hand its session
    /// to one (`spyc/detach`), as `^d` does: answered once the handover is
    /// asked for, or why not, and `ask` is told how it went.
    Detach { ask: crate::mcp::DetachAsk },
    /// Another spyc's look for jars no spyc owns asks whether this spyc holds
    /// the jars at `sockets` (`spyc/holds`, #2037): its saved session lists
    /// each, and each says it has no owner. Answered `{"holds": [bool, …]}`,
    /// one for each, in order.
    HoldsJars { sockets: Vec<std::path::PathBuf> },
    /// `:attach project` in another spyc asks this one to let its session
    /// go (`spyc/release`): saved as no running spyc's, its jars let go, and
    /// spyc gone. The answer names the session's file. `answer` carries the
    /// socket thread's word on writing it: no jar is let go before the write
    /// has returned, and none at all unless it wrote the answer (#1943).
    Release { answer: ReleaseAnswer },
    /// A control request (`spyc/shutdown` and its `spyc/unwritten`,
    /// `spyc/release`, `spyc/upgrade`) asks to be acted on (#1406). The loop
    /// answers the socket of the session jar this spyc runs in, whose own check
    /// of `token` the socket thread then asks for, or refuses: a spyc in no
    /// session jar of its own takes none, and a request with no token is
    /// refused. `refused` tells the loop the jar refused the token, for it to
    /// say so.
    Authorize {
        method: String,
        token: Option<String>,
        refused: Option<String>,
    },
    /// What Claude Code's statusline told `spyc --statusline` in a pane: the
    /// plan's rate-limit windows, the context window and the vim mode.
    /// Fire-and-forget.
    Statusline {
        pane_id: String,
        statusline: crate::agent::claude_statusline::Statusline,
    },
    /// Fire-and-forget telemetry: an agent invoked the named MCP tool. Sent by
    /// the socket dispatch for EVERY `tools/call` (read tools included, which
    /// are otherwise served on the socket thread and never reach the main
    /// loop), so the `A` overlay can show cumulative per-tool call counts. The
    /// reply is ignored.
    ToolCalled {
        name: String,
        /// The socket connection it came over (`None` in the read-only stdio
        /// fallback), so `:activity dump` can count calls per connection.
        conn: Option<u64>,
    },
    /// A socket connection sent its first `initialize`: an agent's MCP session
    /// began. `pane_id` is the tab it bound to, `None` when unattributed. The
    /// status hook's one-shot `report_status` calls never initialize, so they
    /// never appear here. The reply is ignored.
    ConnectionInitialized { conn: u64, pane_id: Option<String> },
    /// An initialized connection is bound to `project` (#99): after its
    /// `ConnectionInitialized`, and again whenever it binds later, as when its
    /// project closes. The reply is ignored.
    ConnectionBound {
        conn: u64,
        project: crate::project_id::ProjectId,
    },
    /// An initialized connection closed. The reply is ignored.
    ConnectionClosed { conn: u64 },
    /// The socket server received a message it couldn't frame/parse and dropped
    /// it. Surfaced as a status-line warning so a silent drop can't hide a
    /// client/framing bug (a bare-newline `--report-status` reporter went
    /// unnoticed for days exactly because the drop was silent). `detail` is the
    /// parse error. The reply is ignored.
    MalformedSocketMessage { detail: String },
    /// What an agent in a tab on another host asks (`mcp::far`, #2182). Its
    /// tab and that tab's host are this spyc's own word for the connection,
    /// never the agent's, and the loop looks for that very tab each time.
    Far {
        pane_id: String,
        host: String,
        ask: FarAsk,
    },
}

/// What the loop answers for an agent on another host. A claim's paths are
/// this machine's where the host's path map gives them.
#[derive(Debug)]
pub enum FarAsk {
    /// Its tab and its host's path map: `{"pane": {"id", "tab", "label"},
    /// "map": [[there, here], …]}`.
    About,
    /// `register_scope` for its own tab.
    Claim {
        paths: Vec<String>,
        intent: String,
        pr: Option<String>,
        note: Option<String>,
    },
    /// Its own tab's claims.
    Claims,
    /// `release_scope`, for a claim of its own tab's alone.
    Release { id: u64 },
}

impl McpCommand {
    /// Whether it changes what the session keeps (a column's directory,
    /// filter or picks, the projects open, a worktree a column may be in, the
    /// scope registry), so it waits while `^d`'s session jar starts: the
    /// spyc there restores the session as saved before it.
    pub const fn changes_the_session(&self) -> bool {
        matches!(
            self,
            Self::NavigateTo { .. }
                | Self::SetFilter { .. }
                | Self::PickFiles { .. }
                | Self::ClearPicks
                | Self::CreateWorktree { .. }
                | Self::RemoveWorktree { .. }
                | Self::CleanWorktree { .. }
                | Self::OpenWorktree { .. }
                | Self::RegisterScope { .. }
                | Self::ReleaseScope { .. }
                | Self::Far {
                    ask: FarAsk::Claim { .. } | FarAsk::Release { .. },
                    ..
                }
                | Self::Release { .. }
                | Self::Shutdown { .. }
        )
    }

    /// Whether serving it changes nothing a frame shows but the activity
    /// overlay's counts: it reads the session, or tells of a tool call or a
    /// wait's end. A
    /// post for the agent board is one, as a board in view asks for its own
    /// frame (`App::settle_agent_board`), and so is a read of it.
    /// `GetPaneInfo` isn't one: its worker may last until spyc shows it cooks.
    pub const fn only_reads(&self) -> bool {
        matches!(
            self,
            Self::ToolCalled { .. }
                | Self::CallerContext { .. }
                | Self::ListScopes
                | Self::PostToBoard { .. }
                | Self::ReadBoard { .. }
                | Self::WaitEnded { .. }
                | Self::HoldsJars { .. }
                | Self::Far {
                    ask: FarAsk::About | FarAsk::Claims,
                    ..
                }
        )
    }

    /// A command that records something (a connection's start or end, a tool
    /// call's tally, a statusline report, a wait's end, an older spyc's word), or
    /// `spyc shutdown`'s ask to save and quit.
    pub const fn is_notice(&self) -> bool {
        matches!(
            self,
            Self::Statusline { .. }
                | Self::Disconnected { .. }
                | Self::Shutdown { .. }
                | Self::UpgradeAnswered { .. }
                | Self::ConnectionInitialized { .. }
                | Self::ConnectionBound { .. }
                | Self::ConnectionClosed { .. }
                | Self::WaitEnded { .. }
                | Self::ToolCalled { .. }
        )
    }
}

/// Response sent back to the MCP thread after command execution.
#[derive(Debug)]
pub enum McpResponse {
    Ok { message: String },
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::{REPORT_NOTE_CHARS, ReleaseAnswer, report_note};
    use std::time::Duration;

    /// A note is drawn in the pane divider's diagnostics and the agent HUD, so
    /// nothing in it may move the cursor, colour the terminal or reorder text.
    #[test]
    fn report_note_keeps_only_printable_text_on_one_line() {
        assert_eq!(report_note("CI on #641").as_deref(), Some("CI on #641"));
        assert_eq!(
            report_note("  CI\n\ton  #641\r\n").as_deref(),
            Some(r"CI\n\ton #641")
        );
        assert_eq!(
            report_note("\u{1b}[31mred\u{1b}[0m \u{9b}2J").as_deref(),
            Some(r"\u{1b}[31mred\u{1b}[0m \u{9b}2J"),
            "ESC and the C1 CSI are control characters"
        );
        assert_eq!(
            report_note("abc\u{202E}fed\u{200B}x\u{2066}y\u{FEFF}").as_deref(),
            Some(r"abc\u{202e}fed\u{200b}x\u{2066}y\u{feff}")
        );
        for empty in ["", "   ", "\n\t "] {
            assert_eq!(report_note(empty), None, "{empty:?}");
        }
    }

    #[test]
    fn report_note_is_cut_at_its_character_cap() {
        let exact = "é".repeat(REPORT_NOTE_CHARS);
        assert_eq!(report_note(&exact).as_deref(), Some(exact.as_str()));
        let cut = report_note(&"é".repeat(REPORT_NOTE_CHARS + 1)).unwrap();
        assert!(
            unicode_width::UnicodeWidthStr::width(cut.as_str()) <= REPORT_NOTE_CHARS,
            "{cut}"
        );
        assert!(
            cut.starts_with("éé") && cut.ends_with(" more chars)"),
            "{cut}"
        );
    }

    /// #1868: the characters its own list missed, among them the Arabic letter
    /// mark, an invisible operator, a deprecated format control, the soft
    /// hyphen and a tag character.
    #[test]
    fn report_note_escapes_every_format_character() {
        let note = report_note("a\u{061C}b\u{2064}c\u{206A}d\u{00AD}e\u{E0041}f").unwrap();
        assert_eq!(note, r"a\u{61c}b\u{2064}c\u{206a}d\u{ad}e\u{e0041}f");
    }

    /// #1943: only the socket thread's word that it wrote the answer lets a
    /// release's jars go; a failed write, a thread gone without a word, and
    /// a write not begun within the cap each keep them, and say why.
    #[test]
    fn a_release_goes_on_only_with_the_word_that_its_answer_was_written() {
        let cap = Duration::from_millis(300);
        let mut said = Vec::new();
        assert_eq!(
            ReleaseAnswer::written().written_within(cap, &mut said),
            Ok(())
        );
        let (say, answer) = ReleaseAnswer::new(None);
        say.say(Err("its write failed: Broken pipe".into()));
        let failed = answer.written_within(cap, &mut said);
        assert!(failed.is_err_and(|why| why.contains("Broken pipe")));
        let (say, answer) = ReleaseAnswer::new(None);
        drop(say);
        let gone = answer.written_within(cap, &mut said);
        assert!(gone.is_err_and(|why| why.contains("without a word")));
        assert!(said.is_empty(), "said it waited: {said:?}");
        let (_say, answer) = ReleaseAnswer::new(None);
        let late = answer.written_within(cap, &mut said);
        assert!(late.is_err_and(|why| why.contains("within")));
        let said = String::from_utf8(said).unwrap();
        assert!(said.contains("waiting for its answer"), "{said:?}");
    }

    /// Whether the far end of a connection has been closed: it reads the end
    /// of it, where an open one has nothing to read yet.
    fn closed(theirs: &std::os::unix::net::UnixStream) -> bool {
        use std::io::Read as _;
        theirs.set_nonblocking(true).unwrap();
        matches!((&*theirs).read(&mut [0; 1]), Ok(0))
    }

    /// #1947: the end of the wait cancels a write that hasn't begun, and
    /// closes the asking connection, so the write never begins.
    #[test]
    fn the_end_of_the_wait_cancels_a_write_that_hasnt_begun() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let (writer, answer) = ReleaseAnswer::new(Some(ours));
        let late = answer.written_within(Duration::ZERO, &mut Vec::new());
        assert!(late.is_err_and(|why| why.contains("hadn't begun")));
        assert!(!writer.begin(), "a cancelled write began");
        assert!(closed(&theirs), "the asking connection is still open");
    }

    /// #1947: a write that had begun when the wait ended decides, past the
    /// end of the wait: here it goes, and the connection stays open.
    #[test]
    fn a_write_begun_before_the_end_of_the_wait_decides() {
        /// Says on `tx` what the wait says.
        struct Told(std::sync::mpsc::Sender<String>);
        impl std::io::Write for Told {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.send(String::from_utf8_lossy(buf).into_owned());
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let (writer, answer) = ReleaseAnswer::new(Some(ours));
        assert!(writer.begin(), "the write didn't begin");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let word = std::thread::scope(|s| {
            s.spawn(move || {
                let mut heard = String::new();
                while !heard.contains("the write decides") {
                    heard.push_str(&rx.recv().unwrap());
                }
                writer.say(Ok(()));
            });
            answer.written_within(Duration::ZERO, &mut Told(tx))
        });
        assert_eq!(word, Ok(()), "a write that had begun was cancelled");
        assert!(!closed(&theirs), "the asking connection was closed");
    }

    /// #1947: a write that fails, perhaps part-way, closes the asking
    /// connection, so the spyc that asked takes nothing from what arrived.
    #[test]
    fn a_failed_write_closes_the_asking_connection() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let (writer, answer) = ReleaseAnswer::new(Some(ours));
        assert!(writer.begin());
        writer.failed();
        writer.say(Err("its write failed: written part-way".into()));
        let word = answer.written_within(Duration::ZERO, &mut Vec::new());
        assert!(word.is_err_and(|why| why.contains("part-way")));
        assert!(closed(&theirs), "the asking connection is still open");
    }

    /// The begin and the cancel race, both ways, many times, on a real
    /// socket: the loop's word is Ok exactly when the asker read the whole
    /// answer.
    #[test]
    fn r1947_begin_and_cancel_race_one_wins() {
        use std::io::{Read as _, Write as _};
        const MSG: &[u8] = &[b'x'; 64];
        let (mut went, mut kept) = (0u32, 0u32);
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for i in 0..20_000u32 {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            // Set while `ours` is open: macOS refuses a socket option once
            // the peer has closed (EINVAL, #1940).
            theirs
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut w = ours.try_clone().unwrap();
            let (writer, answer) = ReleaseAnswer::new(Some(ours));
            let (s1, s2) = (next() % 3000, next() % 3000);
            let go = std::sync::Arc::new(std::sync::Barrier::new(2));
            let go2 = go.clone();
            let t = std::thread::spawn(move || {
                go2.wait();
                for _ in 0..s1 {
                    std::hint::spin_loop();
                }
                if !writer.begin() {
                    return;
                }
                let r = w.write_all(MSG);
                if r.is_err() {
                    writer.failed();
                }
                writer.say(r.map_err(|e| e.to_string()));
            });
            go.wait();
            for _ in 0..s2 {
                std::hint::spin_loop();
            }
            let word = answer.written_within(Duration::ZERO, &mut Vec::new());
            t.join().unwrap();
            drop(answer);
            let mut got = Vec::new();
            let _ = (&theirs).read_to_end(&mut got);
            assert_eq!(
                word.is_ok(),
                got.len() == MSG.len(),
                "iteration {i}: the loop's word {word:?}, the asker read {} of {} bytes",
                got.len(),
                MSG.len()
            );
            if word.is_ok() {
                went += 1;
            } else {
                kept += 1;
            }
        }
        eprintln!("r1947 race: {went} went, {kept} kept");
        assert!(
            went > 100 && kept > 100,
            "the race went one way: {went} went, {kept} kept"
        );
    }
}
