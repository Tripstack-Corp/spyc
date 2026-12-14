//! The resume token an agent's exit banner names, read from a pane's
//! scrollback, and the UUID shape codex and agy tokens take.

/// Scan pane scrollback (most recent lines last) for the exit banner Claude
/// prints on quit: `Resume this session with:` / `claude --resume <token>`.
/// Returns the token (a UUID or a session name). Searches in reverse so the
/// most recent banner wins.
pub fn extract_claude_resume_token(lines: &[String]) -> Option<String> {
    for line in lines.iter().rev() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("claude --resume ")
            && let Some(tok) = rest.split_whitespace().next()
        {
            let tok = tok.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    None
}

/// Scan `lines` in reverse (most-recent banner wins) for the first line
/// containing any of `markers`, returning the whitespace-delimited token
/// immediately after the marker when it satisfies `valid`. Uses `find`
/// (not `strip_prefix`) so a leading "To continue this session, run "
/// prefix and any trailing colour-reset bytes on the same render line are
/// tolerated.
///
/// Shared by the codex / agy extractors below. (The claude extractor stays
/// separate: it anchors with `strip_prefix` and accepts a session *name*,
/// not just a UUID.)
fn extract_token_after(
    lines: &[String],
    markers: &[&str],
    valid: impl Fn(&str) -> bool,
) -> Option<String> {
    for line in lines.iter().rev() {
        let trimmed = line.trim();
        for marker in markers {
            if let Some(idx) = trimmed.find(marker) {
                let rest = &trimmed[idx + marker.len()..];
                if let Some(tok) = rest.split_whitespace().next() {
                    let tok = tok.trim();
                    if valid(tok) {
                        return Some(tok.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Scan pane scrollback for the exit banner codex prints on a clean exit:
/// `To continue this session, run codex resume <UUID>`. Returns just the
/// UUID — codex doesn't have thread-name resume tokens.
pub fn extract_codex_resume_token(lines: &[String]) -> Option<String> {
    extract_token_after(lines, &["codex resume "], is_uuid)
}

/// Scan pane scrollback for the exit banner agy prints on exit
/// (`agy --conversation <UUID>` or its `-c` short form). Returns the UUID.
pub fn extract_agy_resume_token(lines: &[String]) -> Option<String> {
    extract_token_after(lines, &["agy --conversation ", "agy -c "], is_uuid)
}

/// True if `token` looks like a UUID (8-4-4-4-12 hex).
pub fn is_uuid(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, b) in bytes.iter().enumerate() {
        match i {
            8 | 13 | 18 | 23 => {
                if *b != b'-' {
                    return false;
                }
            }
            _ => {
                if !b.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}
