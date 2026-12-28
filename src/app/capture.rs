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
    /// Accumulated raw bytes for the pager (ANSI included).
    pub buffer: Vec<u8>,
    /// Incrementally parsed lines mirroring `buffer` so streaming ticks parse
    /// only newly arrived chunks rather than re-parsing the full buffer.
    pub lines: super::util::IncrementalAnsiLines,
    /// Delta cursor against the live streaming pager's `lines` deque.
    pub pager_sync: super::util::PagerSyncCursor,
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
    /// Full, uncapped output spilled to disk (see [`CaptureSpill`]). The live
    /// `buffer` front-trims its head at `TASK_BUFFER_CAP` to bound the per-tick
    /// re-parse, which silently drops the START of a large capture — fatal for
    /// newest-first output like `git log`. This spill preserves everything so
    /// the finished pager renders the whole thing. `None` when the spill file
    /// couldn't be created (graceful fallback to `buffer`) or for a
    /// `:fg`-promoted task (whose head was already gone).
    pub full_log: Option<CaptureSpill>,
    /// Its jar's start still under way: its host is a stand-in until that
    /// start lands (`app::capture_starts`).
    pub jar_start: Option<u64>,
}

/// On-disk spill of a `!` capture's full, uncapped output. Lives in the
/// session-scoped spill dir (`Runtime::capture_spill_dir`), so it outlives any
/// single pager close — closed captures sit on the pager's back/forward history
/// — but is removed with that dir at shutdown, never per-capture.
pub struct CaptureSpill {
    /// Append handle for the live tee.
    pub file: std::fs::File,
    /// Path, for reading the whole thing back when the capture finishes.
    pub path: std::path::PathBuf,
    /// Bytes written so far — bounds the spill to `CAPTURE_SPILL_MAX` so a
    /// runaway `!yes` can't fill the disk.
    pub bytes: u64,
}
