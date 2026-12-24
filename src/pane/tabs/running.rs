//! The agent a shell tab is running.

/// An agent a shell tab is running, as `shell_agents` detected it in the
/// pty's foreground process group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunningAgent {
    pub kind: crate::state::sessions::AgentKind,
    pub pid: u32,
    pub started_epoch_secs: u64,
    /// Out of the foreground without exiting: stopped with `^Z`, or sent to
    /// the background. The tab reads as its shell until the agent is back.
    pub backgrounded: bool,
    /// A codex started without `--no-daemon`, so it may run on codex's shared
    /// daemon, whose hooks can't name this tab: its dot follows output.
    pub on_shared_daemon: bool,
}
