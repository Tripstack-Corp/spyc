//! The variable assignments a shell command line opens with
//! (`FOO=1 BAR="a b" claude`): where they end, so a pane's `exec` goes after
//! them and the program is read past them. Whether that `exec` may go there at
//! all: only the shell itself can run a line of several commands. And a line's
//! settings with their values left out, for what is shown or kept in a log.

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

/// `command` with each setting's value elided, `FOO=… claude`, for text that
/// is kept or shown: a token passed to a program this way stays out of it.
/// Leading assignments come out one space apart; a later `NAME=value` (after
/// another command, to `env`, in a script handed to a shell) is elided where
/// it stands, and where its end isn't sure the rest of the line goes with it.
/// A long option's (`--model=x`) is no setting. A command with none comes
/// back as it is.
pub fn without_values(command: &str) -> String {
    let (assignments, rest) = split_assignments(command);
    if assignments.is_empty() {
        return values_elided(command);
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
        words.push(values_elided(rest));
    }
    words.join(" ")
}

/// `text` with the value of each setting in it elided, wherever it is. Where
/// a value ends is sure only outside quotes and expansions and on the first
/// line: a quoted word may be the setting whole or a script, and a later line
/// a here-document's.
fn values_elided(text: &str) -> String {
    let mut out = String::new();
    let (mut kept, mut at) = (0, 0);
    let (mut line, mut sure) = (Line::default(), true);
    while let Some(c) = text[at..].chars().next() {
        if c == '=' && names_a_setting(&text[..at]) {
            out.push_str(&text[kept..=at]);
            out.push('…');
            let end = word_end(text, at + 1).filter(|_| sure && line.is_bare());
            let Some(end) = end else {
                return out;
            };
            (kept, at) = (end, end);
            line = Line::default();
            continue;
        }
        sure = sure && c != '\n' && line.read(&text[..at], c);
        at += c.len_utf8();
    }
    out + &text[kept..]
}

/// Whether `before`, the text up to an `=`, ends in a setting's name
/// (`A`, `A[0]`, `"A"`, `-eA`, `?key`) rather than a long option's.
fn names_a_setting(before: &str) -> bool {
    let named = before.strip_suffix('+').unwrap_or(before);
    if named.ends_with(['"', '\'', ']', '}', ')']) {
        return true;
    }
    let begins = [' ', '\t', '\n', '"', '\'', '`', ';', '&', '|', '('];
    let word = named.rsplit(begins).next().unwrap_or_default();
    let option = word.starts_with("--") && !word.contains('=');
    !option && word.contains(|c: char| c.is_alphanumeric() || c == '_')
}

/// The name of the program `command` runs, for a message or a label: its
/// [`program_word`], with no value in it when the line can't be split.
pub fn program_name(command: &str) -> String {
    let word = program_word(command).unwrap_or(command.trim());
    word.split_once('=')
        .map_or_else(|| word.to_string(), |(name, _)| format!("{name}=…"))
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
    word.split_once('=').is_some_and(|(name, _)| is_name(name))
}

/// Whether `command` opens with an assignment, `NAME=` or `NAME+=`, even one
/// whose end [`split_assignments`] can't tell.
pub fn opens_with_assignment(command: &str) -> bool {
    let opening = command.trim_start_matches(ENDS).split_once('=');
    opening.is_some_and(|(name, _)| is_name(name.strip_suffix('+').unwrap_or(name)))
}

/// The commands of the shell's own, its reserved words among them, that `exec`
/// can't run, or runs as something else: macOS has a `/usr/bin/cd`, which
/// changes no directory but its own. sh's, bash's and zsh's, and fish's few
/// that no program is named for. Not zsh's `log`, since macOS's program of
/// that name is what `log stream` means, nor its `r`, since R's is.
const SHELLS_OWN: &str = "\
    ! - . : [ [[ alias and autoload begin bg bind bindkey break builtin bye caller case cd \
    chdir command compgen complete compopt continue coproc declare dirs disable disown do echo \
    echotc echoti emulate enable eval exec exit export false fc fg float for foreach function \
    functions getln getopts hash help history if integer jobs kill let limit local logout \
    mapfile nocorrect noglob not or popd print printf private pushd pushln pwd read \
    readarray readonly rehash repeat return sched select set setopt shift shopt source suspend switch \
    test time times trap true ttyctl type typeset ulimit umask unalias unfunction unhash \
    unlimit unset unsetopt until vared wait whence where which while zcompile zformat zle zmodload \
    zparseopts zregexparse zstyle { }";

/// Whether `command`, past its leading assignments, is one program with its
/// arguments and redirections, so that `exec` can give it the shell's place.
/// `false` for several commands, for one of the shell's own, and in doubt: a
/// line without its `exec` runs all the same, and one with an `exec` that
/// doesn't belong there loses what comes after it.
pub fn is_one_program(command: &str) -> bool {
    let line = &command[program_start(command)..];
    let word = line.split([' ', '\t', '\n', ';', '<', '>']).next();
    let word = word.unwrap_or_default();
    let redirects_first =
        line[word.len()..].starts_with(['<', '>']) && word.chars().all(|c| c.is_ascii_digit());
    let name = word.replace(['\\', '\'', '"'], "");
    !redirects_first
        && !name.is_empty()
        && !opens_with_assignment(line)
        && !name.contains("]=")
        // zsh reads a group in `{a b}`.
        && !name.starts_with('{')
        && !SHELLS_OWN.split(' ').any(|own| own == name)
        && is_one_command(line)
}

/// Whether the shell reads `text` as one simple command, a `;` or a newline at
/// its end aside. `false` when it can't be told, as with a comment and more
/// lines: a quote in the comment is none.
fn is_one_command(text: &str) -> bool {
    let mut line = Line::default();
    for (at, c) in text.char_indices() {
        let after = &text[at + c.len_utf8()..];
        // The `&` of `2>&1`, the `|` of `>|`, the `(` of `<(a; b)`.
        let of_a_redirection = matches!(line.prev, Some('<' | '>'));
        let bare = line.is_bare();
        if bare {
            match c {
                ';' | '\n' => return after.trim_matches(ENDS).is_empty(),
                '&' if !of_a_redirection && !after.starts_with('>') => return false,
                '|' if line.prev != Some('>') => return false,
                '(' if !of_a_redirection && line.prev != Some('$') => return false,
                ')' => return false,
                '#' if line.prev.is_none_or(|p| BLANKS.contains(&p))
                    && after.trim_end_matches(ENDS).contains('\n') =>
                {
                    return false;
                }
                _ => {}
            }
        }
        if !line.read(&text[..at], c) {
            return false;
        }
        if bare && c == '(' && of_a_redirection {
            line.open.push(Open::Paren);
        }
    }
    line.is_bare()
}

/// A POSIX variable name.
fn is_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| !c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where the shell word starting at `start` ends: the next unquoted blank
/// outside `$(…)` and `${…}`. `None` when it can't tell (an unclosed quote
/// or expansion, or what [`Line::read`] can't follow) or the word carries an
/// unquoted operator or newline, which would make the line more than one
/// simple command.
fn word_end(s: &str, start: usize) -> Option<usize> {
    let mut line = Line::default();
    for (i, c) in s[start..].char_indices() {
        let at = start + i;
        if line.is_bare() {
            if BLANKS.contains(&c) {
                return Some(at);
            }
            let expands = c == '(' && line.prev == Some('$');
            if "\n;&|<>()".contains(c) && !expands {
                return None;
            }
        }
        if !line.read(&s[start..at], c) {
            return None;
        }
    }
    line.is_bare().then_some(s.len())
}

/// A quote or an expansion a command line has open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Single,
    /// `$'…'`, in which some shells read a `\'` as a quote and some don't.
    Ansi,
    Double,
    Backtick,
    /// `$(…)`, or a `(…)` in one.
    Paren,
    /// `${…}`.
    Brace,
}

/// What is open at a place in a command line, read a character at a time.
#[derive(Default)]
struct Line {
    open: Vec<Open>,
    escaped: bool,
    prev: Option<char>,
    here_doc: bool,
}

impl Line {
    /// Whether the next character stands in no quote or expansion and is not
    /// escaped.
    const fn is_bare(&self) -> bool {
        self.open.is_empty() && !self.escaped
    }

    /// Whether a `'` is itself here: in double quotes, or in a `${…}` in them.
    fn quotes_a_quote(&self) -> bool {
        let within = self.open.iter().rev().find(|open| **open != Open::Brace);
        within == Some(&Open::Double)
    }

    /// Read `c`, which comes after `before`. `false` at what can't be followed
    /// from here on: a `\'` in `$'…'`, and in `$(…)` a comment, a
    /// here-document or a `case`, whose patterns end in a `)` of their own.
    fn read(&mut self, before: &str, c: char) -> bool {
        let prev = self.prev.replace(c);
        if std::mem::take(&mut self.escaped) {
            self.prev = None;
            return true;
        }
        let within = self.open.last().copied();
        match (within, c) {
            // An escaped backslash: every shell ends the quote at a `'` after it.
            (Some(Open::Ansi), '\\') if prev == Some('\\') => self.prev = None,
            (Some(Open::Ansi), '\'') if prev == Some('\\') => return false,
            (Some(Open::Single | Open::Ansi), '\'')
            | (Some(Open::Double), '"')
            | (Some(Open::Backtick), '`')
            | (Some(Open::Paren), ')')
            | (Some(Open::Brace), '}') => {
                self.open.pop();
            }
            (Some(Open::Single | Open::Ansi), _) => {}
            (_, '\\') => self.escaped = true,
            (Some(Open::Backtick), _) => {}
            (_, '`') => self.open.push(Open::Backtick),
            (_, '"') => self.open.push(Open::Double),
            (_, '\'') if self.quotes_a_quote() => {}
            (_, '\'') if prev == Some('$') => self.open.push(Open::Ansi),
            (_, '\'') => self.open.push(Open::Single),
            (_, '(') if prev == Some('$') || within == Some(Open::Paren) => {
                self.open.push(Open::Paren);
            }
            (_, '{') if prev == Some('$') => self.open.push(Open::Brace),
            (Some(Open::Paren), '#') => {
                return !prev.is_some_and(|p| p == '(' || p == ';' || ENDS.contains(&p));
            }
            (Some(Open::Paren), '<') if prev == Some('<') => self.here_doc = true,
            (Some(Open::Paren), '\n') if self.here_doc => return false,
            (Some(Open::Paren), c) if ENDS.contains(&c) => return !begins_a_case(before),
            _ => {}
        }
        true
    }
}

/// Whether `before` ends in the `case` of a `case … in`, where a command may
/// begin, rather than in an argument.
fn begins_a_case(before: &str) -> bool {
    let begins = ["(", ";", "\n", "|", "&", "{", " do", " then", " else"];
    before.strip_suffix("case").is_some_and(|before| {
        let ahead = before.trim_end_matches(BLANKS);
        begins.iter().any(|b| ahead.ends_with(b))
    })
}

#[cfg(test)]
mod tests {
    use super::{program_name, program_word, split_assignments, without_values};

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
            ("sh -c \"FOO=\\\"a b\\\" x\"", "sh -c \"FOO=…"),
            ("export FOO=tok; claude", "export FOO=…"),
            ("FOO=tok; claude", "FOO=…"),
            ("FOO='open claude", "FOO=…"),
            ("A=1 make B=tok all", "A=… make B=… all"),
            ("curl https://x/?key=tok -s", "curl https://x/?key=… -s"),
            ("A=\"$(echo \"t k\")\" cat", "A=… cat"),
            ("A=$'t k\\\\' B=x cat", "A=… B=… cat"),
            ("A=\"${B:-\"t k\"}\" cat", "A=… cat"),
            ("env A=\"`echo \"t k\"`\" cat", "env A=… cat"),
            ("env A=t\\ k cat", "env A=… cat"),
            ("A[0]=tok cat", "A[0]=… cat"),
            ("A[$i]+=tok cat", "A[$i]+=… cat"),
            ("env A==tok cat", "env A=… cat"),
            ("env \"A\"=tok cat", "env \"A\"=… cat"),
            ("env my-var=tok cat", "env my-var=… cat"),
            ("docker run -eA=tok x", "docker run -eA=… x"),
            ("docker run --env=A=tok x", "docker run --env=A=… x"),
        ] {
            assert_eq!(without_values(cmd), kept, "{cmd}");
        }
    }

    /// Where a setting stands inside quotes or an expansion, on a later line,
    /// or past what this scanner can't read, where its value ends isn't sure,
    /// and the rest of the line goes with it.
    #[test]
    fn without_values_drops_the_rest_where_a_values_end_isnt_sure() {
        for (cmd, kept) in [
            ("env 'A=t k' cat", "env 'A=…"),
            ("export \"A=t k\"", "export \"A=…"),
            ("docker run -e 'A=t k' x", "docker run -e 'A=…"),
            ("docker run --env='A=t k' x", "docker run --env='A=…"),
            ("sh -c 'A=\"t k\" cat'", "sh -c 'A=…"),
            ("echo $(A=t k) x", "echo $(A=…"),
            ("cat <<E\nA=t k\nE", "cat <<E\nA=…"),
            ("cat <<E\nit's\nA=t k\nE", "cat <<E\nit's\nA=…"),
            ("A=$'x\\'y k' cat", "A=…"),
            ("A=$'x\\\\\\'y k' cat", "A=…"),
            ("A=(t k) cat", "A=…"),
            ("A=$(case x in x) echo t k;; esac) cat", "A=…"),
        ] {
            assert_eq!(without_values(cmd), kept, "{cmd}");
        }
    }

    #[test]
    fn a_programs_name_holds_no_value() {
        for (cmd, name) in [
            ("FOO=tok claude --x", "claude"),
            ("FOO=tok; claude", "FOO=…"),
            ("FOO='open claude", "FOO=…"),
            ("FOO=tok", "FOO=…"),
        ] {
            assert_eq!(program_name(cmd), name, "{cmd}");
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
