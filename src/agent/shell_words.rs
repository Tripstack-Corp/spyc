//! A shell command line as words and operators, for what reads one without
//! running it: [`super::resume`] and [`super::behind_a_shell`].

/// `raw`, a shell word, as the program reads it: without its quotes. One
/// holding an expansion `shlex` can't read is left as written.
pub(super) fn unquoted(raw: &str) -> String {
    match shlex::split(raw).as_deref() {
        Some([word]) => word.clone(),
        _ => raw.to_string(),
    }
}

/// What a stretch of a shell command line is, by [`shell_pieces`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Piece {
    /// A word, its quotes and expansions included.
    Word,
    /// A redirection's operator, and the descriptor it names.
    Redirect,
    /// What ends a command: `;`, `&&`, `|`, a parenthesis, a newline.
    Separator,
}

#[cfg(test)]
thread_local! {
    /// How many bytes of command lines this thread has read, a byte read
    /// twice counted twice.
    pub(super) static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count `bytes` more as read, for the tests.
pub(super) fn count_read(bytes: usize) {
    #[cfg(test)]
    READ.set(READ.get() + bytes);
    #[cfg(not(test))]
    let _ = bytes;
}

/// `cmd`'s words and operators, in order, by their bytes in it. Every split is
/// at an ASCII byte, so each range is a slice of `cmd`.
pub(super) fn shell_pieces(cmd: &str) -> Vec<(Piece, std::ops::Range<usize>)> {
    let next = |at: usize| next_piece(cmd, piece_start(cmd, at));
    std::iter::successors(next(0), |(_, last)| next(last.end)).collect()
}

/// Where in `cmd` the first piece at `i` or after it starts.
pub(super) fn piece_start(cmd: &str, mut i: usize) -> usize {
    let (bytes, from) = (cmd.as_bytes(), i);
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() && !is_shell_operator(b) {
            i += 1;
        } else if b == b'\\' && bytes.get(i + 1) == Some(&b'\n') {
            // The line goes on.
            i += 2;
        } else {
            break;
        }
    }
    count_read(i - from);
    i
}

/// The piece of `cmd` that starts at `start` ([`piece_start`]); `None` at its
/// end.
pub(super) fn next_piece(cmd: &str, start: usize) -> Option<(Piece, std::ops::Range<usize>)> {
    let bytes = cmd.as_bytes();
    let b = *bytes.get(start)?;
    let (piece, end) = if is_shell_operator(b) {
        let run = bytes[start..].iter().take_while(|b| is_shell_operator(**b));
        let end = start + run.count();
        if cmd[start..end].contains(['<', '>']) {
            (Piece::Redirect, end)
        } else {
            (Piece::Separator, end)
        }
    } else {
        let end = shell_word_end(bytes, start);
        let descriptor = matches!(bytes.get(end), Some(b'<' | b'>'))
            && bytes[start..end].iter().all(u8::is_ascii_digit);
        if descriptor {
            (Piece::Redirect, end)
        } else {
            (Piece::Word, end)
        }
    };
    count_read(end - start);
    Some((piece, start..end))
}

const fn is_shell_operator(b: u8) -> bool {
    matches!(b, b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')' | b'\n')
}

/// Where the shell word starting at `i` ends: at the first blank or operator
/// outside quotes, an escape and a command substitution.
fn shell_word_end(bytes: &[u8], mut i: usize) -> usize {
    let mut quote = None;
    while let Some(&b) = bytes.get(i) {
        match b {
            _ if quote == Some(b) => quote = None,
            _ if quote == Some(b'\'') => {}
            b'\\' => i += 1,
            b'`' => i = matching(bytes, i + 1, None, b'`'),
            // `$'…'`, where a backslash escapes a quote.
            b'$' if quote.is_none() && bytes.get(i + 1) == Some(&b'\'') => {
                i += 2;
                while bytes.get(i).is_some_and(|b| *b != b'\'') {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = matching(bytes, i + 2, Some(b'('), b')');
            }
            b'\'' | b'"' if quote.is_none() => quote = Some(b),
            _ if quote.is_none() && (b.is_ascii_whitespace() || is_shell_operator(b)) => break,
            _ => {}
        }
        i += 1;
    }
    i.min(bytes.len())
}

/// Where the `close` is that ends what was opened just before `i`, past any
/// pair nested in it; the end of `bytes` when nothing closes it.
pub(super) fn matching(bytes: &[u8], i: usize, open: Option<u8>, close: u8) -> usize {
    let mut depth = 1_usize;
    let at = bytes.iter().skip(i).position(|b| {
        if *b == close {
            depth -= 1;
        } else if Some(*b) == open {
            depth += 1;
        }
        depth == 0
    });
    at.map_or(bytes.len(), |at| i + at)
}

/// Whether the shell may read the word `raw` as anything but one word, the
/// same wherever it stands: a `~` that begins it, or a glob, a brace or an
/// expansion outside quotes.
pub(super) fn expands(raw: &str) -> bool {
    raw.starts_with('~')
        || outside_quotes(raw, |rest| rest.starts_with(['*', '?', '[', '{', '$', '`']))
}

/// Whether `raw` has a command substitution outside quotes, whose output the
/// shell splits into words.
pub(super) fn substitutes(raw: &str) -> bool {
    outside_quotes(raw, |rest| rest.starts_with("$(") || rest.starts_with('`'))
}

/// Whether `found` holds for `raw` from any character that is outside quotes
/// and not escaped.
fn outside_quotes(raw: &str, found: impl Fn(&str) -> bool) -> bool {
    let (mut quote, mut escaped) = (None, false);
    raw.char_indices().any(|(i, c)| {
        if std::mem::take(&mut escaped) {
            return false;
        }
        match c {
            '\\' if quote != Some('\'') => escaped = true,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            _ if quote == Some(c) => quote = None,
            _ => return quote.is_none() && found(&raw[i..]),
        }
        false
    })
}
