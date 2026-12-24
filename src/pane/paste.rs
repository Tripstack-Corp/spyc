//! A paste's bytes, marked as one (bracketed paste) for a program that asks.

/// What a program prints to ask for pastes to be marked, or not to be.
pub const fn mode(on: bool) -> &'static [u8] {
    if on { b"\x1b[?2004h" } else { b"\x1b[?2004l" }
}

/// Wrap `text` in bracketed-paste markers so the receiving child app (claude,
/// an editor, …) sees it as one paste block rather than line-by-line.
///
/// Any bracketed-paste markers already inside `text` are stripped first: a
/// paste containing a literal `\x1b[201~` would otherwise close the block
/// early, and the child would interpret the tail as keystrokes/commands
/// (paste injection — the reason terminals sanitize paste content too).
pub fn bracketed_paste(text: &str) -> Vec<u8> {
    let cleaned = text.replace("\u{1b}[200~", "").replace("\u{1b}[201~", "");
    let mut buf = Vec::with_capacity(cleaned.len() + 12);
    buf.extend_from_slice(b"\x1b[200~");
    buf.extend_from_slice(cleaned.as_bytes());
    buf.extend_from_slice(b"\x1b[201~");
    buf
}

/// Encode a paste for a pane child. Wrap in bracketed-paste markers only when
/// the child has the mode on (`child_bracketed`) — otherwise send raw, the way
/// the `Capture` sink already does: a shell that never enabled DECSET 2004
/// (a remote `/bin/sh` over ssh, `csh`) takes the literal `\e[200~`/`\e[201~`
/// bytes as input and runs a multi-line paste line-by-line.
pub(super) fn paste_bytes_for_pane(text: &str, child_bracketed: bool) -> Vec<u8> {
    if child_bracketed {
        bracketed_paste(text)
    } else {
        text.as_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::{bracketed_paste, paste_bytes_for_pane};

    #[test]
    fn wraps_plain_text() {
        assert_eq!(bracketed_paste("hello"), b"\x1b[200~hello\x1b[201~");
    }

    /// A child with the mode on (claude/codex/shell that enabled DECSET 2004)
    /// gets the wrapped block; a child without it gets the bytes raw so the
    /// literal markers aren't injected as input.
    #[test]
    fn pane_paste_wraps_only_when_child_enabled_the_mode() {
        assert_eq!(
            paste_bytes_for_pane("ls -la", true),
            b"\x1b[200~ls -la\x1b[201~"
        );
        assert_eq!(paste_bytes_for_pane("ls -la", false), b"ls -la");
    }

    /// The regression: multi-line paste into a shell that never enabled the
    /// mode must not carry any `\e[200~`/`\e[201~` bytes (they'd land as the
    /// stray input seen when pasting into a remote `/bin/sh` over ssh).
    #[test]
    fn raw_pane_paste_has_no_bracket_markers() {
        let out = paste_bytes_for_pane("line one\nline two\n", false);
        assert_eq!(out, b"line one\nline two\n");
        let s = String::from_utf8(out).unwrap();
        assert!(!s.contains("\x1b[200~"));
        assert!(!s.contains("\x1b[201~"));
    }

    #[test]
    fn strips_embedded_end_marker_to_block_injection() {
        // A paste carrying its own end marker must not be able to close the
        // block early and have its tail run as keystrokes/commands.
        let out = bracketed_paste("safe\x1b[201~rm -rf /\x1b[200~more");
        assert_eq!(out, b"\x1b[200~saferm -rf /more\x1b[201~");
        // Exactly one opening and one closing marker remain.
        let s = String::from_utf8(out).unwrap();
        assert_eq!(s.matches("\x1b[200~").count(), 1);
        assert_eq!(s.matches("\x1b[201~").count(), 1);
    }
}
