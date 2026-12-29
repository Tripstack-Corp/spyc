//! A shell command line as words and operators, for what reads one without
//! running it: [`super::resume`] and [`super::behind_a_shell`].

/// `raw`, a shell word, as the program reads it: without its quotes. One
/// holding an expansion `shlex` can't read is left as written.
pub(super) fn unquoted(raw: &str) -> String {
    let plain = if raw.contains("$'") {
        without_dollar_quotes(raw)
    } else {
        raw.to_owned()
    };
    match shlex::split(&plain).as_deref() {
        Some([word]) => word.clone(),
        _ => raw.to_string(),
    }
}

/// `raw` with each `$'…'`, which `shlex` doesn't know, in single quotes.
fn without_dollar_quotes(raw: &str) -> String {
    let (mut out, mut quote) = (String::new(), None);
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' && quote.is_none() && chars.next_if_eq(&'\'').is_some() {
            let text = dollar_quoted(&mut chars).replace('\'', r"'\''");
            out.extend(["'", text.as_str(), "'"]);
            continue;
        }
        out.push(c);
        match c {
            '\\' if quote != Some('\'') => out.extend(chars.next()),
            '\'' | '"' if quote.is_none() => quote = Some(c),
            _ if quote == Some(c) => quote = None,
            _ => {}
        }
    }
    out
}

/// What the `$'…'` that `chars` are in says, up to its end.
fn dollar_quoted(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut text = String::new();
    while let Some(c) = chars.next().filter(|c| *c != '\'') {
        if c != '\\' {
            text.push(c);
            continue;
        }
        let Some(escaped) = chars.next() else { break };
        let read = match escaped {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'a' => '\x07',
            'b' => '\x08',
            'e' | 'E' => '\x1b',
            'f' => '\x0c',
            'v' => '\x0b',
            'x' => numbered(chars, 0, (16, 2)),
            'u' => numbered(chars, 0, (16, 4)),
            'U' => numbered(chars, 0, (16, 8)),
            '\\' | '\'' | '"' | '?' => escaped,
            '0'..='7' => numbered(chars, u32::from(escaped) - u32::from('0'), (8, 2)),
            _ => {
                text.push('\\');
                escaped
            }
        };
        text.push(read);
    }
    text
}

/// The character whose number begins with `number` and goes on with at most
/// `most` digits of `chars`.
fn numbered(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    mut number: u32,
    (radix, most): (u32, usize),
) -> char {
    for _ in 0..most {
        let Some(digit) = chars.peek().and_then(|c| c.to_digit(radix)) else {
            break;
        };
        chars.next();
        number = number * radix + digit;
    }
    char::from_u32(number).unwrap_or(char::REPLACEMENT_CHARACTER)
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

/// Count `bytes` more as read.
#[cfg(test)]
pub(super) fn count_read(bytes: usize) {
    READ.set(READ.get() + bytes);
}

/// Only the tests count.
#[cfg(not(test))]
pub(super) const fn count_read(_: usize) {}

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
        let end = Reader::of(cmd).word(start);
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

/// How deep substitutions in substitutions are read.
const DEEPEST: u8 = 32;

/// Finds where what a shell command line opens ends, going through it once.
/// Each `usize` it is given or gives is a place in `bytes`; what has no end
/// ends with them.
struct Reader<'a> {
    bytes: &'a [u8],
    /// How many substitutions it is in.
    depth: u8,
    /// Whether it found the end of each substitution where the shell does.
    sure: bool,
}

impl<'a> Reader<'a> {
    const fn of(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            depth: 0,
            sure: true,
        }
    }

    /// Where the word starting at `i` ends: at the first blank or operator
    /// outside quotes, an escape and a command substitution.
    fn word(&mut self, mut i: usize) -> usize {
        while let Some(&b) = self.bytes.get(i) {
            if b == b'\\' {
                i += 2;
            } else if let Some(end) = self.opened(i) {
                i = end + 1;
            } else if b.is_ascii_whitespace() || is_shell_operator(b) {
                break;
            } else {
                i += 1;
            }
        }
        i.min(self.bytes.len())
    }

    /// Where the quotes or the command substitution that open at `i`, outside
    /// quotes, close; `None` when none do.
    fn opened(&mut self, i: usize) -> Option<usize> {
        Some(match (self.bytes[i], self.bytes.get(i + 1)) {
            (b'\'', _) => self.closing(i + 1, b'\'', false),
            (b'"', _) => self.double_quote(i + 1),
            (b'`', _) => self.closing(i + 1, b'`', true),
            (b'$', Some(b'\'')) => self.closing(i + 2, b'\'', true),
            (b'$', Some(b'(')) => self.substitution(i + 2),
            _ => return None,
        })
    }

    /// The first `close` from `i` on, and with `escapes` none after a
    /// backslash.
    fn closing(&self, mut i: usize, close: u8, escapes: bool) -> usize {
        while let Some(&b) = self.bytes.get(i).filter(|b| **b != close) {
            i += if escapes && b == b'\\' { 2 } else { 1 };
        }
        i.min(self.bytes.len())
    }

    /// The `"` that ends the text in double quotes from `i` on.
    fn double_quote(&mut self, mut i: usize) -> usize {
        while let Some(&b) = self.bytes.get(i).filter(|b| **b != b'"') {
            let substitutes = b == b'`' || self.bytes[i..].starts_with(b"$(");
            let end = substitutes.then(|| self.opened(i)).flatten();
            i = end.unwrap_or(i) + if b == b'\\' { 2 } else { 1 };
        }
        i.min(self.bytes.len())
    }

    /// The `)` that ends the substitution whose text starts at `i`.
    fn substitution(&mut self, i: usize) -> usize {
        self.depth += 1;
        let end = (self.depth <= DEEPEST).then(|| self.parenthesis(i));
        self.depth -= 1;
        end.flatten().unwrap_or_else(|| {
            self.sure = false;
            self.bytes.len()
        })
    }

    /// The `)` that ends the script starting at `i`. Its comments and the
    /// lines of its here-documents are text. `None` when it has no end, or a
    /// here-document in it has none.
    fn parenthesis(&mut self, mut i: usize) -> Option<usize> {
        // `$((1 << 2))` has neither. Over several lines it may be a subshell.
        let arithmetic = self.bytes.get(i) == Some(&b'(');
        let mut open = 0_usize;
        // The here-documents whose lines begin after this one: whether tabs may
        // stand before the last line, and what that line is.
        let mut begun: Vec<(bool, String)> = Vec::new();
        // Whether a word may begin here.
        let mut begins = true;
        while let Some(&b) = self.bytes.get(i) {
            let first = begins;
            begins = b.is_ascii_whitespace() || is_shell_operator(b);
            let rest = &self.bytes[i..];
            match b {
                b')' if open == 0 => {
                    self.sure &= begun.is_empty();
                    return Some(i);
                }
                b')' => open -= 1,
                b'(' => open += 1,
                b'\\' => {
                    // The line goes on.
                    begins = first && rest.get(1) == Some(&b'\n');
                    i += 1;
                }
                b'\n' if arithmetic => self.sure = false,
                b'\n' => {
                    for (tabs, name) in std::mem::take(&mut begun) {
                        i = self.document_end(i, tabs, name.as_bytes())?;
                    }
                }
                b'#' if first && !arithmetic => {
                    i = self.closing(i, b'\n', false);
                    continue;
                }
                b'<' if rest.starts_with(b"<<<") => i += 2,
                b'<' if rest.starts_with(b"<<") && !arithmetic => {
                    let tabs = rest.get(2) == Some(&b'-');
                    let mut from = i + 2 + usize::from(tabs);
                    while matches!(self.bytes.get(from), Some(b' ' | b'\t')) {
                        from += 1;
                    }
                    i = self.word(from);
                    let name = String::from_utf8_lossy(&self.bytes[from..i]);
                    begun.push((tabs, unquoted(&name)));
                    continue;
                }
                _ => {
                    // `${x%)}`: the `)` ends nothing, and is read as if it did.
                    let name = rest.strip_prefix(b"${").unwrap_or_default();
                    let mut name = name.iter().take_while(|b| !matches!(b, b'}' | b'$' | b'`'));
                    self.sure &= !name.any(|b| *b == b')');
                    // A pattern's `)` in it closes nothing.
                    let case = first && rest.starts_with(b"case");
                    self.sure &= !(case && rest.get(4).is_some_and(u8::is_ascii_whitespace));
                    i = self.opened(i).unwrap_or(i);
                }
            }
            i += 1;
        }
        None
    }

    /// Where the here-document whose lines begin after the newline at `i`
    /// ends: at the end of the first that is `name`, `tabs` before it or not.
    fn document_end(&self, i: usize, tabs: bool, name: &[u8]) -> Option<usize> {
        let mut at = i + 1;
        let mut lines = self.bytes.get(at..)?.split(|b| *b == b'\n');
        let end = lines.find_map(|line| {
            let end = at + line.len();
            at = end + 1;
            let indent = line.iter().take_while(|b| tabs && **b == b'\t').count();
            (&line[indent..] == name).then_some(end)
        });
        count_read(end.unwrap_or(self.bytes.len()) - i);
        end
    }
}

/// Whether spyc can't tell where a substitution in `cmd` ends, so that what
/// follows it may be read wrongly.
pub(super) fn loses_its_place(cmd: &str) -> bool {
    shell_pieces(cmd).into_iter().any(|(_, span)| {
        count_read(span.len());
        let mut reader = Reader::of(&cmd[span]);
        reader.word(0);
        !reader.sure
    })
}

/// Where the `$(…)`, `${…}` or `` `…` `` that opens at `i` in `text` closes;
/// `None` when none does.
pub(super) fn expansion_end(text: &str, i: usize) -> Option<usize> {
    let rest = &text.as_bytes()[i..];
    if !rest.starts_with(b"${") {
        let opens = rest.starts_with(b"$(") || rest.starts_with(b"`");
        return opens.then(|| Reader::of(text).opened(i)).flatten();
    }
    let mut open = 0_usize;
    let end = rest.iter().position(|b| {
        match b {
            b'{' => open += 1,
            b'}' => open -= 1,
            _ => {}
        }
        *b == b'}' && open == 0
    });
    Some(end.map_or(text.len(), |end| i + end))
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
            '\\' if quote.is_none_or(|(_, escapes)| escapes) => escaped = true,
            // `$'…'`, where a backslash escapes a quote.
            '$' if quote.is_none() && raw[i + 1..].starts_with('\'') => {
                quote = Some(('\'', true));
                escaped = true;
            }
            '\'' | '"' if quote.is_none() => quote = Some((c, c == '"')),
            _ if quote.is_some_and(|(end, _)| end == c) => quote = None,
            _ => return quote.is_none() && found(&raw[i..]),
        }
        false
    })
}
