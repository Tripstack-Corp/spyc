//! The variable assignments a shell command line opens with
//! (`FOO=1 BAR="a b" claude`): where they end, so a pane's `exec` goes after
//! them and the program is read past them.

/// `command` as its leading assignments and the rest, each trimmed:
/// `("FOO=1 BAR='a b'", "claude --x")`. A command with no assignments, or one
/// this scanner can't split safely (an open quote, an operator inside an
/// assignment word, a newline), is all rest: `("", command)`.
pub fn split_assignments(command: &str) -> (&str, &str) {
    let start = program_start(command);
    (
        command[..start].trim_matches(ENDS),
        command[start..].trim_matches(ENDS),
    )
}

/// `command` with each leading assignment's value elided, `FOO=… claude`,
/// for text that is kept: a token passed to a program this way stays out of
/// it. A command with no assignments comes back as it is.
pub fn without_values(command: &str) -> String {
    let (assignments, rest) = split_assignments(command);
    if assignments.is_empty() {
        return command.to_string();
    }
    let mut words = Vec::new();
    let mut at = 0;
    while at < assignments.len() {
        let end = word_end(assignments, at).unwrap_or(assignments.len());
        if let Some((name, _)) = assignments[at..end].split_once('=') {
            words.push(format!("{name}=…"));
        }
        at = assignments.len() - assignments[end..].trim_start().len();
    }
    if !rest.is_empty() {
        words.push(rest.to_string());
    }
    words.join(" ")
}

/// What ends a shell word: a space or a tab. Other whitespace, a no-break
/// space among it, is part of the word, as the shell reads it.
const BLANKS: [char; 2] = [' ', '\t'];

/// What ends the program word, and is trimmed off either end: a blank, or a
/// newline, which ends the shell's command line.
const ENDS: [char; 3] = [' ', '\t', '\n'];

/// The word naming the program `command` runs, past any leading assignments.
pub fn program_word(command: &str) -> Option<&str> {
    command[program_start(command)..]
        .split(ENDS)
        .find(|word| !word.is_empty())
}

/// Where `command`'s program word begins: past leading blanks and
/// assignments, or past leading blanks alone when [`split_assignments`]
/// would leave the command whole.
pub fn program_start(command: &str) -> usize {
    let past_blanks = |at: usize| command.len() - command[at..].trim_start_matches(BLANKS).len();
    let first = past_blanks(0);
    let mut at = first;
    while at < command.len() {
        let Some(end) = word_end(command, at) else {
            return first;
        };
        if !is_assignment(&command[at..end]) {
            return at;
        }
        at = past_blanks(end);
    }
    at
}

/// `NAME=…` with a POSIX name: unquoted, so the shell takes it as an
/// assignment rather than a word.
pub fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    name.chars().next().is_some_and(|c| !c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where the shell word starting at `start` ends: the next unquoted blank
/// outside `$(…)` and `${…}`. `None` when it can't tell (an unclosed quote
/// or expansion) or the word carries an unquoted operator or newline, which
/// would make the line more than one simple command.
fn word_end(s: &str, start: usize) -> Option<usize> {
    let mut chars = s[start..].char_indices().peekable();
    let mut depth = 0usize;
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next()?;
            }
            '\'' => {
                chars.find(|&(_, c)| c == '\'')?;
            }
            '"' | '`' => loop {
                match chars.next()?.1 {
                    '\\' => {
                        chars.next()?;
                    }
                    q if q == c => break,
                    _ => {}
                }
            },
            '$' if matches!(chars.peek(), Some((_, '(' | '{'))) => {
                chars.next();
                depth += 1;
            }
            '(' | '{' if depth > 0 => depth += 1,
            ')' | '}' if depth > 0 => depth -= 1,
            '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' if depth == 0 => return None,
            c if BLANKS.contains(&c) && depth == 0 => return Some(start + i),
            _ => {}
        }
    }
    (depth == 0).then_some(s.len())
}

#[cfg(test)]
mod tests {
    use super::{program_word, split_assignments, without_values};

    #[test]
    fn leading_assignments_split_from_the_program() {
        assert_eq!(split_assignments("FOO=1 claude"), ("FOO=1", "claude"));
        assert_eq!(
            split_assignments("  A=1   B='x y' C=\"p q\" D=a\\ b  prog --flag  "),
            ("A=1   B='x y' C=\"p q\" D=a\\ b", "prog --flag")
        );
        assert_eq!(
            split_assignments("P=$(echo a b) Q=`echo c d` R=${X:-e f} prog"),
            ("P=$(echo a b) Q=`echo c d` R=${X:-e f}", "prog")
        );
    }

    #[test]
    fn a_command_without_assignments_is_all_program() {
        for cmd in [
            "claude",
            "env FOO=1 claude",
            "a/b=c prog",
            "1A=2 prog",
            "\"A\"=1 prog",
            "",
        ] {
            assert_eq!(split_assignments(cmd), ("", cmd.trim()), "{cmd}");
        }
    }

    /// A newline ends the program word, as it ends the shell's command line.
    #[test]
    fn a_newline_ends_the_program_word() {
        assert_eq!(program_word("claude\n--resume x"), Some("claude"));
    }

    /// Only a space or a tab ends a shell word: a no-break space, which
    /// macOS's Option-Space types, is part of one, as the shell reads it.
    #[test]
    fn a_no_break_space_is_part_of_a_word() {
        assert_eq!(
            split_assignments("FOO=a\u{a0}b claude"),
            ("FOO=a\u{a0}b", "claude")
        );
        assert_eq!(program_word("\u{a0}claude x"), Some("\u{a0}claude"));
    }

    #[test]
    fn without_values_keeps_the_names_and_the_program() {
        assert_eq!(
            without_values("A=tok   B='x y' C=\"p q\" D=$(echo a b) claude --x"),
            "A=… B=… C=… D=… claude --x"
        );
        assert_eq!(without_values("FOO=1"), "FOO=…");
        for cmd in ["claude --x", "claude --model=opus", "test a == b"] {
            assert_eq!(without_values(cmd), cmd);
        }
    }

    /// A value is elided wherever the line gives it: after another command, to
    /// `env`, in a script handed to a shell, or in a line that can't be split.
    /// Past a value whose end can't be told, nothing is kept.
    #[test]
    fn without_values_keeps_no_value_later_in_the_line() {
        for (cmd, kept) in [
            ("cd x && FOO=tok claude", "cd x && FOO=… claude"),
            ("env FOO='t k' claude --x", "env FOO=… claude --x"),
            ("sh -c 'FOO=tok claude'", "sh -c 'FOO=…"),
            ("export FOO=tok; claude", "export FOO=…"),
            ("FOO=tok; claude", "FOO=…"),
            ("FOO='open claude", "FOO=…"),
            ("A=1 make B=tok all", "A=… make B=… all"),
            ("curl https://x/?key=tok -s", "curl https://x/?key=… -s"),
        ] {
            assert_eq!(without_values(cmd), kept, "{cmd}");
        }
    }

    #[test]
    fn only_assignments_leave_no_program() {
        assert_eq!(split_assignments("FOO=1 BAR=2 "), ("FOO=1 BAR=2", ""));
    }

    /// A line the scanner can't read as one simple command keeps its shape.
    #[test]
    fn an_unsplittable_line_is_left_whole() {
        for cmd in [
            "FOO='open claude",
            "FOO=$(open claude",
            "FOO=1;claude",
            "FOO=1&&claude",
            "FOO=1>x claude",
            "FOO=1\nclaude",
            "claude;ls",
        ] {
            assert_eq!(split_assignments(cmd), ("", cmd), "{cmd}");
        }
    }

    /// Only the opening words count: an operator after the program is the
    /// program's business.
    #[test]
    fn the_rest_is_kept_verbatim() {
        assert_eq!(
            split_assignments("FOO=1 claude && echo 'done; x'"),
            ("FOO=1", "claude && echo 'done; x'")
        );
    }
}
