//! A paste's bytes, marked as one (bracketed paste) for a program that asks.

/// What a program prints to ask for pastes to be marked, or not to be.
pub const fn mode(on: bool) -> &'static [u8] {
    if on { b"\x1b[?2004h" } else { b"\x1b[?2004l" }
}

/// What a marked paste begins and ends with, of one length.
const START: &str = "\x1b[200~";
const END: &str = "\x1b[201~";

/// Wrap `text` in bracketed-paste markers so the receiving child app (claude,
/// an editor, …) sees it as one paste block rather than line-by-line.
///
/// Any bracketed-paste markers already inside `text` are left out: a
/// paste containing a literal `\x1b[201~` would otherwise close the block
/// early, and the child would interpret the tail as keystrokes/commands
/// (paste injection — the reason terminals sanitize paste content too).
pub fn bracketed_paste(text: &str) -> Vec<u8> {
    let mut buf = String::with_capacity(text.len() + START.len() + END.len());
    buf.push_str(START);
    // Looked for in what is kept, not in `text`: with one mark out, what was
    // around it can be another.
    for part in text.split_inclusive('~') {
        buf.push_str(part);
        let kept = &buf[START.len()..];
        if kept.ends_with(START) || kept.ends_with(END) {
            buf.truncate(buf.len() - END.len());
        }
    }
    buf.push_str(END);
    buf.into_bytes()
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

    /// A multi-line paste into a shell that never enabled the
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

    /// Nor may what is left of one mark, once another is taken out of it, be one.
    #[test]
    fn a_mark_within_a_mark_leaves_none() {
        let (on, off) = ("\x1b[200~", "\x1b[201~");
        for text in [
            format!("a\x1b[20{off}1~b"),
            format!("a\x1b[20{on}1~b"),
            format!("a\x1b[2{off}01~b{off}"),
            format!("a\x1b\x1b[20{off}1~[201~b"),
            format!("a\x1b[20\x1b[20{off}1~1~b"),
        ] {
            assert_eq!(bracketed_paste(&text), b"\x1b[200~ab\x1b[201~", "{text:?}");
        }
        // One cut short is no mark.
        assert_eq!(
            bracketed_paste("a~\x1b[201"),
            b"\x1b[200~a~\x1b[201\x1b[201~"
        );
    }
}
