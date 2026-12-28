//! Leaf helper functions with no `App`/`Runtime` dependency: time/byte/text
//! formatting, path + user/host display, a process-group kill, an
//! untracked-file diff, the pure key/refresh predicates the loop consults, and
//! the pty cursor placement the render pass calls. The app-domain glue (`sh_c`
//! → `Effect`, `row_from_entry` → `RowData`) stays in mod.rs.

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ratatui::Frame;

/// Place the terminal cursor where a pty child put it, in frame coordinates.
///
/// Takes the child's screen and the rect it was drawn into rather than reaching
/// for either, which is what lets the `&self` render pass call it.
pub(super) fn place_pty_cursor_from_screen<S: crate::pane::engine::TerminalScreen>(
    frame: &mut Frame,
    screen: &S,
    rect: ratatui::layout::Rect,
) {
    if screen.hide_cursor() {
        return;
    }
    let (cy, cx) = screen.cursor_position();
    if u32::from(cy) >= u32::from(rect.height) || u32::from(cx) >= u32::from(rect.width) {
        return;
    }
    let x = rect.x + cx;
    let y = rect.y + cy;
    frame.set_cursor_position((x, y));
}

/// How long after a focus-switch chord (`^a-j` / `^a-k`) a same-key
/// Press/Repeat is treated as a stray bounce and dropped. Covers
/// system key-repeat (~30-50 ms) and kitty-keyboard Repeat events.
pub(super) const POST_CHORD_BOUNCE_WINDOW: Duration = Duration::from_millis(60);

/// Whether `key` is a stray bounce of a just-completed focus-switch
/// chord that should be swallowed (rather than leaked to the now-
/// focused pane child).
///
/// `resolver_pending` is the resolver's state *before* this key is
/// fed: when a chord is already mid-flight (the user pressed `^a`
/// again), `key` is a legitimate chord completion, not a bounce — so
/// we must not swallow it. Without this clause, rapid repeated
/// `^a-j` / `^a-k` lost every chord after the first (the second `j`/`k`
/// landed inside the bounce window and was dropped before reaching the
/// resolver).
pub(super) fn is_post_chord_bounce(
    stamp: Option<(std::time::Instant, KeyCode)>,
    key: KeyEvent,
    resolver_pending: bool,
) -> bool {
    let Some((at, code)) = stamp else {
        return false;
    };
    at.elapsed() < POST_CHORD_BOUNCE_WINDOW
        && key.code == code
        && matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
        && key.modifiers.is_empty()
        && !resolver_pending
}

/// Decide whether the watcher-driven `refresh_listing` should fire
/// this loop iteration.
///
/// A pure trailing-edge debounce (`now - last_event_at >= refresh_quiet`)
/// gets starved under continuous fs activity — cargo writing into
/// `target/`, claude/agent file streams, IDE autosave bursts — because
/// every new event resets `last_event_at` and the quiet window never
/// arrives. So we ALSO cap the wait at `max_defer` from the *first*
/// event of the current busy stretch, ensuring per-file markers can't
/// stay stale forever just because the FS won't go quiet.
pub(super) fn should_fire_refresh(
    last_event_at: Option<std::time::Instant>,
    last_refresh: std::time::Instant,
    first_event_after_refresh: Option<std::time::Instant>,
    now: std::time::Instant,
    refresh_quiet: Duration,
    max_defer: Duration,
) -> bool {
    let Some(at) = last_event_at else {
        return false;
    };
    let trailing_quiet = now.duration_since(at) >= refresh_quiet;
    let max_wait_exceeded =
        first_event_after_refresh.is_some_and(|first| now.duration_since(first) >= max_defer);
    let rate_ok = now.duration_since(last_refresh) >= refresh_quiet;
    (trailing_quiet || max_wait_exceeded) && rate_ok
}

/// Keys we intercept even when the pane is focused. `ctrl_w_prefix` is false
/// where `^w` is an ordinary key (`[pane] ctrl_w_prefix = false`, the pane
/// focused).
pub(super) const fn is_spyc_meta_when_pane_focused(
    key: KeyEvent,
    resolver_pending: bool,
    ctrl_w_prefix: bool,
) -> bool {
    use crossterm::event::KeyModifiers;
    // Continuation of a multi-key spyc sequence must stay with spyc.
    if resolver_pending {
        return true;
    }
    // Ctrl-\ or F10: always the pane toggle.
    if crate::keymap::is_ctrl_backslash(key) || matches!(key.code, KeyCode::F(10)) {
        return true;
    }
    // Ctrl-A (screen prefix), Ctrl-W (vim pane prefix).
    key.modifiers.contains(KeyModifiers::CONTROL)
        && match key.code {
            KeyCode::Char('a' | 'A') => true,
            KeyCode::Char('w' | 'W') => ctrl_w_prefix,
            _ => false,
        }
}

/// Format a `Duration` in seconds as a compact human string for
/// the activity-monitor uptime field. Forms:
/// - `< 1 m`: `Ns`
/// - `< 1 h`: `Nm Ns`
/// - `< 1 d`: `Nh NNm`
/// - `>= 1 d`: `Nd Nh`
pub fn format_uptime(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else if secs < 86_400 {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    }
}

/// Like [`format_uptime`] but always carries seconds, for the live
/// "running…" timer on streaming captures where the user watches the count
/// tick. Deliberately diverges past one hour: `format_uptime` coarsens to
/// `Nh NNm` (then `Nd Nh`) for a static uptime field, whereas this keeps
/// `Nh Nm Ns` so the seconds stay visible on a long-running command.
/// Forms: `Ns` / `Nm Ns` / `Nh Nm Ns`.
pub fn format_elapsed_hms(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h {}m {}s", secs / 3600, (secs % 3600) / 60, secs % 60)
    } else if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// Build the EOF marker line appended to captures / finished tasks
/// so the "command finished" indicator stays visible at the bottom
/// of the pager even when content fills the viewport. `tail` is
/// rendered after the literal `[EOF — `; pass the exit string
/// (`"exit 0"`, `"killed"`, `"error: ..."`) or any other short
/// status the caller wants surfaced.
pub fn eof_marker_line(tail: &str) -> ratatui::text::Line<'static> {
    use ratatui::style::{Modifier, Style};
    use ratatui::text::{Line, Span};
    Line::from(Span::styled(
        format!("[EOF — {tail}]"),
        Style::default().add_modifier(Modifier::DIM),
    ))
}

/// Normalize captured pty output for the pager.
///
/// Three passes:
///
/// 1. A run of CRs terminating a line (`\r+\n`) → LF (`\n`). The pty's
///    slave side enables ONLCR by default, so a child writing `\n`
///    produces `\r\n` on the master we read from. Without this,
///    ratatui rendering interprets the literal `\r` as carriage return
///    and shorter following lines overlay just the prefix of longer
///    prior ones. It is a *run* because a child that writes its own
///    `\r\n` — OpenSSH's `do_log`, so every `ssh -v` line — comes off
///    the master as `\r\r\n`; collapsing only the last pair leaves a
///    CR at the end of each segment, which pass 2 then reads as an
///    overwrite by nothing and blanks the whole line.
/// 2. Bare `\r` collapse. `git pull`, `npm`, `cargo`, etc. use bare
///    `\r` (no newline) to overwrite a progress line on the same
///    terminal row -- `Counting: 18%\rCounting: 27%\rCounting: 100%`.
///    Real terminals handle this; `ansi-to-tui` does not, so without
///    a fix we render every frame side-by-side as one super-wide
///    line. For each `\n`-delimited segment, we keep only the text
///    after the *last* `\r` -- the same final state a real terminal
///    would show. Trailing CRs are excluded from that search: a CR
///    moves the cursor to column 0 and erases nothing, so a segment
///    ending in one keeps its text. Streaming pagers re-run this every
///    tick, so the user sees live progress (latest frame each redraw).
/// 3. Strip stray ASCII control bytes that aren't whitespace or ANSI
///    escape. Some `git log` commit messages, mboxen, and old-school
///    formatter output carry `\b` (man-page bold trick), `\v`, `\f`,
///    NUL, etc. ratatui can't render them and the host terminal may
///    treat them as cursor controls (backspacing, line-feeding) when
///    we send the bytes through, which fragments rendered Lines and
///    leaves "Buil$er.cs"-style misalignment. We drop them so output
///    is predictable. Kept: `\t` (TAB), `\n` (LF), `\x1b` (ESC for
///    ANSI sequences). Dropped: 0x00-0x08, 0x0B-0x0C, 0x0E-0x1A,
///    0x1C-0x1F, 0x7F.
///
/// ANSI escape sequences never embed bare `\r` and never embed the
/// other control bytes pass 3 strips, so the byte-level passes are
/// safe.
const fn is_dropped_control(b: u8) -> bool {
    matches!(
        b,
        0x00..=0x08 | 0x0b..=0x0c | 0x0e..=0x1a | 0x1c..=0x1f | 0x7f
    )
}

pub fn strip_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut line_start = 0usize;
    let mut pending_crs = false;
    for &b in bytes {
        if b == b'\r' {
            pending_crs = true;
        } else if b == b'\n' {
            out.push(b'\n');
            line_start = out.len();
            pending_crs = false;
        } else {
            if pending_crs {
                out.truncate(line_start);
                pending_crs = false;
            }
            if !is_dropped_control(b) {
                out.push(b);
            }
        }
    }
    out
}

#[cfg(test)]
thread_local! {
    /// Total raw bytes handed to `ansi-to-tui` during a test measurement.
    static ANSI_BYTES_PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Record `n` bytes passed to `ansi-to-tui` for the counting regression tests.
#[cfg(test)]
fn note_ansi_bytes_parsed(n: usize) {
    ANSI_BYTES_PARSED.with(|c| c.set(c.get() + n));
}

/// How many bytes were handed to `ansi-to-tui` while `f` ran.
#[cfg(test)]
pub fn ansi_bytes_parsed_during(f: impl FnOnce()) -> usize {
    ANSI_BYTES_PARSED.with(|c| c.set(0));
    f();
    ANSI_BYTES_PARSED.with(std::cell::Cell::get)
}

fn parse_ansi_lines(cleaned: &[u8]) -> Vec<ratatui::text::Line<'static>> {
    use ansi_to_tui::IntoText;
    #[cfg(test)]
    note_ansi_bytes_parsed(cleaned.len());
    cleaned.into_text().unwrap_or_default().lines
}

/// Append an SGR sequence that reproduces `style` to `out`. Emits nothing when
/// `style` is default so plain text carries zero overhead across chunks.
fn push_style_sgr(style: ratatui::style::Style, out: &mut Vec<u8>) {
    use ratatui::style::{Color, Modifier};
    use std::io::Write as _;

    if style == ratatui::style::Style::default() {
        return;
    }
    let start_len = out.len();
    out.extend_from_slice(b"\x1b[");
    let mut first = true;
    let mut push_param = |out: &mut Vec<u8>, code: u8| {
        if !first {
            out.push(b';');
        }
        first = false;
        let _ = write!(out, "{code}");
    };
    let mut push_color = |out: &mut Vec<u8>, color: Color, is_bg: bool| {
        let base = if is_bg { 40u8 } else { 30u8 };
        let bright = if is_bg { 100u8 } else { 90u8 };
        let ext = if is_bg { 48u8 } else { 38u8 };
        match color {
            Color::Reset => push_param(out, base + 9),
            Color::Black => push_param(out, base),
            Color::Red => push_param(out, base + 1),
            Color::Green => push_param(out, base + 2),
            Color::Yellow => push_param(out, base + 3),
            Color::Blue => push_param(out, base + 4),
            Color::Magenta => push_param(out, base + 5),
            Color::Cyan => push_param(out, base + 6),
            Color::Gray => push_param(out, base + 7),
            Color::DarkGray => push_param(out, bright),
            Color::LightRed => push_param(out, bright + 1),
            Color::LightGreen => push_param(out, bright + 2),
            Color::LightYellow => push_param(out, bright + 3),
            Color::LightBlue => push_param(out, bright + 4),
            Color::LightMagenta => push_param(out, bright + 5),
            Color::LightCyan => push_param(out, bright + 6),
            Color::White => push_param(out, bright + 7),
            Color::Indexed(n) => {
                push_param(out, ext);
                push_param(out, 5);
                push_param(out, n);
            }
            Color::Rgb(r, g, b) => {
                push_param(out, ext);
                push_param(out, 2);
                push_param(out, r);
                push_param(out, g);
                push_param(out, b);
            }
        }
    };
    if let Some(fg) = style.fg {
        push_color(out, fg, false);
    }
    if let Some(bg) = style.bg {
        push_color(out, bg, true);
    }
    let mods = [
        (Modifier::BOLD, 1u8),
        (Modifier::DIM, 2),
        (Modifier::ITALIC, 3),
        (Modifier::UNDERLINED, 4),
        (Modifier::SLOW_BLINK, 5),
        (Modifier::RAPID_BLINK, 6),
        (Modifier::REVERSED, 7),
        (Modifier::HIDDEN, 8),
        (Modifier::CROSSED_OUT, 9),
    ];
    for (flag, code) in mods {
        if style.add_modifier.contains(flag) {
            push_param(out, code);
        }
    }
    if first {
        out.truncate(start_len);
    } else {
        out.push(b'm');
    }
}

/// Cursor tracking how much of an [`IncrementalAnsiLines`] buffer has already
/// been mirrored into a pager's `lines` deque so streaming updates copy only
/// newly committed lines plus the live tail.
#[derive(Debug, Default, Clone, Copy)]
pub struct PagerSyncCursor {
    committed: u64,
    dropped: u64,
    had_tail: bool,
}

/// Incremental CRLF/control normalizer and `ansi-to-tui` parser for streaming
/// `!` captures and background tasks. Each arriving chunk parses only newly
/// completed lines and the current unterminated line, carrying active SGR
/// style across chunk boundaries and capping retained lines to `cap_bytes`.
pub struct IncrementalAnsiLines {
    committed: std::collections::VecDeque<ratatui::text::Line<'static>>,
    line_bytes: std::collections::VecDeque<usize>,
    kept_bytes: usize,
    pending_line: Vec<u8>,
    pending_raw_bytes: usize,
    pending_crs: bool,
    tail_line: Option<ratatui::text::Line<'static>>,
    committed_style: ratatui::style::Style,
    raw_bytes: u64,
    was_trimmed: bool,
    total_committed: u64,
    total_dropped: u64,
    cap_bytes: usize,
}

impl IncrementalAnsiLines {
    /// Create an empty incremental parser bounded at `cap_bytes`.
    #[must_use]
    pub const fn new(cap_bytes: usize) -> Self {
        Self {
            committed: std::collections::VecDeque::new(),
            line_bytes: std::collections::VecDeque::new(),
            kept_bytes: 0,
            pending_line: Vec::new(),
            pending_raw_bytes: 0,
            pending_crs: false,
            tail_line: None,
            committed_style: ratatui::style::Style::new(),
            raw_bytes: 0,
            was_trimmed: false,
            total_committed: 0,
            total_dropped: 0,
            cap_bytes,
        }
    }

    /// Seed an incremental parser from an existing raw buffer.
    #[must_use]
    pub fn from_bytes(bytes: &[u8], cap_bytes: usize) -> Self {
        let mut inc = Self::new(cap_bytes);
        inc.push_bytes(bytes);
        inc
    }

    /// Reset all accumulated state (e.g. when a task's jar replays from scratch).
    pub fn clear(&mut self) {
        self.committed.clear();
        self.line_bytes.clear();
        self.kept_bytes = 0;
        self.pending_line.clear();
        self.pending_raw_bytes = 0;
        self.pending_crs = false;
        self.tail_line = None;
        self.committed_style = ratatui::style::Style::new();
        self.raw_bytes = 0;
        self.was_trimmed = false;
        self.total_committed = 0;
        self.total_dropped = 0;
    }

    /// Total raw bytes fed since creation or the last [`Self::clear`].
    #[must_use]
    pub const fn raw_bytes(&self) -> u64 {
        self.raw_bytes
    }

    /// Whether front-trimming has dropped any committed lines or pending bytes.
    #[must_use]
    pub const fn was_trimmed(&self) -> bool {
        self.was_trimmed
    }

    /// Feed a newly arrived raw chunk, parsing only its newly completed lines
    /// and re-parsing the current unterminated line if any bytes remain.
    pub fn push_bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.raw_bytes += bytes.len() as u64;
        let mut committed_batch = Vec::new();
        let mut batch_line_bytes = Vec::new();

        for &b in bytes {
            if b == b'\r' {
                self.pending_crs = true;
                self.pending_raw_bytes += 1;
            } else if b == b'\n' {
                committed_batch.extend_from_slice(&self.pending_line);
                committed_batch.push(b'\n');
                batch_line_bytes.push(self.pending_raw_bytes + 1);
                self.pending_line.clear();
                self.pending_raw_bytes = 0;
                self.pending_crs = false;
            } else {
                if self.pending_crs {
                    self.pending_line.clear();
                    self.pending_crs = false;
                }
                self.pending_raw_bytes += 1;
                if !is_dropped_control(b) {
                    self.pending_line.push(b);
                }
            }
        }

        if !committed_batch.is_empty() {
            self.commit_batch(&committed_batch, &batch_line_bytes);
        }
        self.trim_to_cap();
        self.refresh_tail();
    }

    fn commit_batch(&mut self, batch: &[u8], line_bytes: &[usize]) {
        let mut input = Vec::with_capacity(batch.len() + 32);
        push_style_sgr(self.committed_style, &mut input);
        input.extend_from_slice(batch);
        // Trailing sentinel on its own line reveals the exact active Style
        // after `batch` according to `ansi-to-tui`'s own parser.
        input.push(b'X');

        let mut parsed = parse_ansi_lines(&input);
        if let Some(sentinel) = parsed.pop()
            && let Some(span) = sentinel.spans.first()
        {
            self.committed_style = span.style;
        }
        let fallback_bytes = line_bytes.last().copied().unwrap_or(1);
        for (idx, line) in parsed.into_iter().enumerate() {
            let bytes = line_bytes.get(idx).copied().unwrap_or(fallback_bytes);
            self.committed.push_back(line);
            self.line_bytes.push_back(bytes);
            self.kept_bytes += bytes;
            self.total_committed += 1;
        }
    }

    fn trim_to_cap(&mut self) {
        if self.cap_bytes == 0 {
            return;
        }
        while self.kept_bytes + self.pending_line.len() > self.cap_bytes
            && !self.committed.is_empty()
        {
            self.committed.pop_front();
            let dropped = self.line_bytes.pop_front().unwrap_or(0);
            self.kept_bytes = self.kept_bytes.saturating_sub(dropped);
            self.total_dropped += 1;
            self.was_trimmed = true;
        }
        if self.pending_line.len() > self.cap_bytes {
            let drop_n = self.pending_line.len() - self.cap_bytes;
            self.pending_line.drain(..drop_n);
            self.was_trimmed = true;
        }
    }

    fn refresh_tail(&mut self) {
        if self.pending_line.is_empty() {
            self.tail_line = None;
            return;
        }
        let mut input = Vec::with_capacity(self.pending_line.len() + 32);
        push_style_sgr(self.committed_style, &mut input);
        input.extend_from_slice(&self.pending_line);
        self.tail_line = parse_ansi_lines(&input).into_iter().next();
    }

    /// Snapshot all currently held lines (committed + optional tail) as a new
    /// deque, e.g. when opening a fresh pager or finalizing an untrimmed capture.
    #[must_use]
    pub fn to_deque(&self) -> std::collections::VecDeque<ratatui::text::Line<'static>> {
        let mut out = self.committed.clone();
        if let Some(tail) = &self.tail_line {
            out.push_back(tail.clone());
        }
        out
    }

    /// Move all currently held lines out into a deque without cloning.
    #[must_use]
    pub fn into_deque(mut self) -> std::collections::VecDeque<ratatui::text::Line<'static>> {
        if let Some(tail) = self.tail_line.take() {
            self.committed.push_back(tail);
        }
        self.committed
    }

    /// Cursor representing a pager that already holds an exact snapshot of the
    /// current lines (for seeding a newly opened streaming pager).
    #[must_use]
    pub const fn synced_cursor(&self) -> PagerSyncCursor {
        PagerSyncCursor {
            committed: self.total_committed,
            dropped: self.total_dropped,
            had_tail: self.tail_line.is_some(),
        }
    }

    /// Apply only the lines added or front-trimmed since `cursor` into `dst`.
    /// Returns how many lines were popped from the front of `dst` (so callers
    /// can adjust scroll offsets if needed).
    pub fn sync_to_pager(
        &self,
        dst: &mut std::collections::VecDeque<ratatui::text::Line<'static>>,
        cursor: &mut PagerSyncCursor,
    ) -> usize {
        if cursor.committed > self.total_committed || cursor.dropped > self.total_dropped {
            *dst = self.to_deque();
            *cursor = self.synced_cursor();
            return 0;
        }
        if cursor.had_tail {
            dst.pop_back();
        }
        let dropped = usize::try_from(self.total_dropped - cursor.dropped).unwrap_or(usize::MAX);
        let added = usize::try_from(self.total_committed - cursor.committed).unwrap_or(usize::MAX);
        if dropped >= dst.len() && added >= self.committed.len() {
            *dst = self.to_deque();
            *cursor = self.synced_cursor();
            return dropped;
        }
        for _ in 0..dropped.min(dst.len()) {
            dst.pop_front();
        }
        let start = self.committed.len().saturating_sub(added);
        for line in self.committed.iter().skip(start) {
            dst.push_back(line.clone());
        }
        if let Some(tail) = &self.tail_line {
            dst.push_back(tail.clone());
            cursor.had_tail = true;
        } else {
            cursor.had_tail = false;
        }
        cursor.committed = self.total_committed;
        cursor.dropped = self.total_dropped;
        dropped
    }
}

/// Turn an accumulated pty buffer into pager lines: normalize CRLF / bare CR
/// via [`strip_crlf`], then ANSI-parse, falling back to empty on a parse
/// error. Shared by the background-task pagers (`:fg` re-attach, the static
/// exited-task view, the live task viewer) and the streaming-capture rebuild,
/// which all built `strip_crlf(buf) → into_text().unwrap_or_default().lines`
/// by hand.
pub fn buffer_to_lines(buffer: &[u8]) -> Vec<ratatui::text::Line<'static>> {
    let cleaned = strip_crlf(buffer);
    parse_ansi_lines(&cleaned)
}

/// Last segment of a path as a displayable String, falling back to the full
/// display if the path has no terminating file-name component (root, `..`).
pub fn path_basename_display(p: &std::path::Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

pub fn user_host_string() -> String {
    let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
    let host = hostname_best_effort();
    format!("{user}@{host}")
}

fn hostname_best_effort() -> String {
    if let Ok(h) = std::env::var("HOSTNAME")
        && !h.is_empty()
    {
        return h;
    }
    if let Some(node) = system_nodename()
        && !node.is_empty()
    {
        return node;
    }
    "localhost".to_string()
}

/// `uname(2)`'s `nodename` is the kernel's `gethostname` value — read it
/// with a syscall instead of fork-execing the `hostname` binary.
///
/// Not cfg-gated: spyc targets unix + WSL only (Windows-native was explicitly
/// rejected), so a non-unix build is expected to fail here the way it already
/// fails on `uzers`, `rustix::termios` and the pty layer.
fn system_nodename() -> Option<String> {
    rustix::system::uname()
        .nodename()
        .to_str()
        .ok()
        .map(str::to_owned)
}

/// Strip ANSI escape sequences from a string and drop remaining
/// non-printable control bytes, leaving only displayable text. Used
/// to sanitize captured pane-prompt buffers before yanking.
pub fn strip_ansi_escapes(s: &str) -> String {
    let stripped = strip_ansi_escapes::strip_str(s);
    stripped
        .chars()
        .filter(|&c| c >= ' ' || c == '\n' || c == '\t')
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `user_host_string` always yields `user@host` with both halves
    /// non-empty — host falls back to `localhost`, user to `user`.
    #[test]
    fn user_host_string_has_nonempty_user_and_host() {
        let s = user_host_string();
        let (user, host) = s.split_once('@').expect("user@host shape");
        assert!(!user.is_empty(), "user half empty: {s}");
        assert!(!host.is_empty(), "host half empty: {s}");
    }

    /// The pager renders `ssh -v` output as text, not as blank rows. Its
    /// stderr lines carry their own `\r\n`, which the capture pty's ONLCR
    /// doubles into `\r\r\n` -- the shape that used to leave every line
    /// empty while the title still counted them.
    #[test]
    fn buffer_to_lines_keeps_cr_cr_lf_terminated_text() {
        let lines = buffer_to_lines(b"debug1: Connecting to 10.49.8.42\r\r\ndebug1: connect\r\r\n");
        let plain: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(
            plain,
            vec!["debug1: Connecting to 10.49.8.42", "debug1: connect"]
        );
    }

    /// `buffer_to_lines` normalizes CRLF and bare-CR progress overwrites the
    /// same way `strip_crlf` does, then yields one pager line per `\n`.
    #[test]
    fn buffer_to_lines_normalizes_and_splits() {
        let lines = buffer_to_lines(b"a\r\nb\nc");
        let plain: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(plain, vec!["a", "b", "c"]);
    }

    /// `IncrementalAnsiLines` produces the exact same styled `Line`s as
    /// `buffer_to_lines` regardless of how chunks split CRLF, `\r\r\n`, bare
    /// `\r` progress overwrites, stray control bytes, or cross-line SGR styles.
    #[test]
    fn incremental_ansi_lines_matches_buffer_to_lines_at_every_chunk_split() {
        let corpus = concat!(
            "\x1b[1;32m   Compiling\x1b[0m spyc v3.1.0\r\n",
            "debug1: Connecting\r\r\n",
            "Counting: 18%\rCounting: 50%\rCounting: 100%\r\n",
            "\x1b[38;5;208;48;2;10;20;30;3;4mstyled line one\n",
            "continues same style across newline\r\n",
            "back to \x1b[0mplain\x07\x08text\r\n",
            "\n",
            "trailing overwrite\rfresh tail\r",
        )
        .as_bytes();
        let expected = buffer_to_lines(corpus);

        for chunk_size in [1usize, 2, 3, 7, 19, 64, corpus.len()] {
            let mut inc = IncrementalAnsiLines::new(1024 * 1024);
            let mut pager = std::collections::VecDeque::new();
            let mut cursor = PagerSyncCursor::default();
            for chunk in corpus.chunks(chunk_size) {
                inc.push_bytes(chunk);
                inc.sync_to_pager(&mut pager, &mut cursor);
            }
            let got: Vec<_> = inc.to_deque().into_iter().collect();
            assert_eq!(
                got, expected,
                "to_deque mismatch for chunk_size={chunk_size}"
            );
            let synced: Vec<_> = pager.into_iter().collect();
            assert_eq!(
                synced, expected,
                "sync_to_pager mismatch for chunk_size={chunk_size}"
            );
        }
    }

    /// Front-trimming bounds memory at `cap_bytes` and reports `was_trimmed()`,
    /// while `sync_to_pager` drops the same leading lines from the pager deque.
    #[test]
    fn incremental_ansi_lines_trims_head_at_cap_and_syncs_delta() {
        let mut inc = IncrementalAnsiLines::new(40);
        let mut pager = std::collections::VecDeque::new();
        let mut cursor = PagerSyncCursor::default();
        for i in 0..20 {
            inc.push_bytes(format!("line_{i:02}\n").as_bytes());
            inc.sync_to_pager(&mut pager, &mut cursor);
        }
        assert!(inc.was_trimmed());
        assert_eq!(pager, inc.to_deque());
        assert!(pager.len() < 20);
        let last: String = pager
            .back()
            .unwrap()
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(last, "line_19");
    }
}
