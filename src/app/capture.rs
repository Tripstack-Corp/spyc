//! Foreground `!` shell capture (`PendingCapture`). The child runs
//! under a PTY so programs that open `/dev/tty` for prompts — sudo,
//! ssh, gpg — see the slave PTY instead of bleeding onto our real
//! terminal. A reader thread feeds bytes into the channel; while the
//! capture is live, typed keys are forwarded to the child via the
//! master writer so the user can answer prompts, and Ctrl+C kills the
//! child outright.
//!
//! The capture lifecycle (spawn, drain, `:fg`/`^Z` round-trip, pager attach)
//! stays in `app` and reads these fields directly, so the struct and its fields
//! are `pub`.

use crate::pane::output_tail::OutputTail;
use crate::pane::pty_host::PtyHost;

/// Background capture for a `!` command. The child runs under a PTY
/// (so programs that open `/dev/tty` for prompts — sudo, ssh, gpg —
/// see the slave PTY instead of bleeding onto our real terminal).
/// A reader thread feeds bytes into the channel. While the capture is
/// live, typed keys are forwarded to the child via the master writer
/// so the user can answer prompts. Ctrl+C kills the child outright.
pub struct PendingCapture {
    /// Shared pty kernel (master / writer / child / reader-thread / event
    /// channel / closed / exit_status / last_size). `BackgroundTask` and `Pane`
    /// hold the same.
    pub host: PtyHost,
    /// The last raw bytes for the pager (ANSI included), which shows these and
    /// keeps the lines of those before them (`ui::pager::output`).
    pub buffer: OutputTail,
    /// Which pager is its own (`PagerView::capture`), whichever project is in
    /// view.
    pub pager: u32,
    pub title: String,
    pub cmd_display: String,
    /// When the capture started — for the elapsed timer.
    pub started: std::time::Instant,
    /// True once the reader thread has sent all output.
    pub finished: bool,
    /// Set when this capture was promoted from a previously-backgrounded
    /// task via `:fg`. ^Z will reuse the same id when re-backgrounding so
    /// the user sees `task #3` consistently across the round-trip.
    pub original_id: Option<u32>,
    /// Its jar's start still under way: its host is a stand-in until that
    /// start lands (`app::capture_starts`).
    pub jar_start: Option<u64>,
}
