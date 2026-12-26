//! A pane's bytes for the debug dump and the key trace.

use std::io::Write as _;

/// Append raw pty bytes to the `SPYC_PTY_DEBUG` dump. Owner-only in the
/// state dir — never the old world-readable, symlink-followable
/// `/tmp/spyc_pty_debug.bin` (raw pty bytes can carry secrets the child
/// printed). One helper so the two dump sites (this worker and
/// `PtyHost::drain`) can't drift: the /tmp→state-dir hardening once
/// landed in `drain` but missed the copy in `parser_worker`.
pub(super) fn append_pty_debug(bytes: &[u8]) {
    if let Some(mut f) = crate::state::open_state_file_append("spyc_pty_debug.bin") {
        let _ = f.write_all(bytes);
    }
}

/// Human-readable preview of bytes for `key_trace::log_tx`. ASCII
/// printables stay as-is; controls render with `^X` notation
/// (CR → `^M`, ESC → `^[`, etc.). Truncated past 32 bytes so a
/// large paste doesn't dump the whole buffer into the log.
pub(super) fn preview_bytes(bytes: &[u8]) -> String {
    const MAX: usize = 32;
    let slice = &bytes[..bytes.len().min(MAX)];
    let mut out = String::with_capacity(slice.len() * 2 + 2);
    out.push('"');
    for &b in slice {
        match b {
            0x20..=0x7e if b != b'"' && b != b'\\' => out.push(b as char),
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\r' => out.push_str("^M"),
            b'\n' => out.push_str("^J"),
            b'\t' => out.push_str("^I"),
            0x1b => out.push_str("^["),
            0x00..=0x1f => {
                use std::fmt::Write;
                let _ = write!(out, "^{}", (b + b'@') as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "\\x{b:02x}");
            }
        }
    }
    out.push('"');
    if bytes.len() > MAX {
        use std::fmt::Write;
        let _ = write!(out, "+{}", bytes.len() - MAX);
    }
    out
}
