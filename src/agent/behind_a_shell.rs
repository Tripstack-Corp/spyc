//! An agent a command starts though it doesn't begin with one: `sh -c 'claude
//! "fix it"'`, `cat notes | claude -p`, `cd x && claude "fix it"`. Only what the
//! command line says is read. An agent that a script in a file, a substitution
//! or another program starts isn't seen, nor one in text piped to a shell.
//!
//! A program named by a variable may be an agent, so a command that starts one
//! counts as giving a prompt, but for `$SHELL`, `$EDITOR` and the like.

use super::shell_words::{Piece, matching, shell_pieces, unquoted};

/// Words that run the command after them, options and values of their own
/// between.
const RUN_THE_REST: &[&str] = &[
    "!",
    "{",
    "builtin",
    "caffeinate",
    "chronic",
    "command",
    "do",
    "doas",
    "elif",
    "else",
    "env",
    "eval",
    "exec",
    "if",
    "ionice",
    "nice",
    "noglob",
    "nohup",
    "script",
    "setsid",
    "stdbuf",
    "sudo",
    "then",
    "time",
    "timeout",
    "until",
    "while",
    "xargs",
];
const SHELLS: &[&str] = &["bash", "dash", "fish", "ksh", "sh", "zsh"];
/// Variables that name a program, and never an agent.
const NAME_NO_AGENT: &[&str] = &["BROWSER", "EDITOR", "PAGER", "VISUAL"];
/// Programs that run nothing of a here-document they are given.
const SHOW_TEXT: &[&str] = &[
    "cat", "echo", "grep", "head", "less", "more", "printf", "sort", "tail", "true", "wc",
];
/// How far `sh -c` in `sh -c` is read. Past it a script may do anything.
const DEEPEST: u8 = 8;

/// Whether `command` by itself gives an agent it starts a prompt or runs it
/// once, or spyc can't tell: no hint and no conversation is asked about.
pub fn command_gives_a_prompt(command: &str) -> bool {
    let agent = super::detect(command);
    if agent.kind() == crate::state::sessions::AgentKind::Other {
        gives_an_agent_a_prompt(command)
    } else {
        agent.gives_a_prompt(command)
    }
}

/// Whether `command` starts an agent that isn't its first program, and gives
/// it a prompt or runs it once, or spyc can't tell whether it does.
pub(super) fn gives_an_agent_a_prompt(command: &str) -> bool {
    in_script(command, false, 0)
}

/// [`gives_an_agent_a_prompt`], `fed` when something writes to `script`.
fn in_script(script: &str, fed: bool, depth: u8) -> bool {
    if depth == DEEPEST {
        return true;
    }
    let (script, documents) = without_text(script);
    let script = script.as_str();
    let pieces = shell_pieces(script);
    // Whether the command before writes to this one.
    let mut piped = false;
    let mut simple = pieces.split_inclusive(|(piece, _)| *piece == Piece::Separator);
    let gives = simple.any(|part| {
        let (last, words) = part.split_last().expect("a split has a piece");
        let ends = last.0 == Piece::Separator;
        let words = if ends { words } else { part };
        let gives = in_simple(script, words, fed || piped, depth);
        let ended_by = if ends { &script[last.1.clone()] } else { "" };
        // `(` after a pipe opens what it writes to.
        piped = ended_by.replace("||", "").contains('|')
            || (piped && words.is_empty() && ended_by.chars().all(|c| c == '('));
        gives
    });
    // A shell may be what reads a here-document, or run the file it goes to.
    gives
        || (!only_shows_text(script, &pieces)
            && (documents.iter()).any(|document| in_script(document, false, depth + 1)))
}

/// `script` without its comments and the lines of its here-documents, whose
/// quotes are no quotes of the shell's, and those documents.
fn without_text(script: &str) -> (String, Vec<&str>) {
    let (mut out, mut documents) = (String::new(), Vec::new());
    // The documents that begin at the end of this line: whether tabs may stand
    // before the last line, and what that line is.
    let mut begun: Vec<(bool, String)> = Vec::new();
    let mut rest = script;
    'read: loop {
        let (mut opens, mut tabs) = (false, false);
        for (piece, span) in shell_pieces(rest) {
            let text = &rest[span.clone()];
            match piece {
                Piece::Redirect => {
                    opens = text.ends_with("<<") && !text.ends_with("<<<");
                    tabs = false;
                }
                Piece::Word if opens => {
                    let named = text.strip_prefix('-');
                    tabs |= named.is_some();
                    let named = named.unwrap_or(text);
                    // `<<- EOF`: the name is the next word.
                    if !named.is_empty() {
                        begun.push((tabs, unquoted(named)));
                        opens = false;
                    }
                }
                Piece::Word if text.starts_with('#') => {
                    out.push_str(&rest[..span.start]);
                    let comment = &rest[span.start..];
                    rest = comment.find('\n').map_or("", |end| &comment[end..]);
                    continue 'read;
                }
                Piece::Separator if !begun.is_empty() && text.contains('\n') => {
                    let line_ends = text.find('\n').map_or(span.end, |at| span.start + at + 1);
                    out.push_str(&rest[..line_ends]);
                    rest = &rest[line_ends..];
                    for (tabs, name) in std::mem::take(&mut begun) {
                        if let Some((document, after)) = document_to(rest, tabs, &name) {
                            documents.push(document);
                            rest = after;
                        }
                    }
                    continue 'read;
                }
                Piece::Word | Piece::Separator => {}
            }
        }
        out.push_str(rest);
        return (out, documents);
    }
}

/// `text` up to the line that is `name`, and what is after that line; `None`
/// when no line is.
fn document_to<'a>(text: &'a str, tabs: bool, name: &str) -> Option<(&'a str, &'a str)> {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let next = at + line.len();
        let line = line.trim_end_matches('\n');
        let line = if tabs {
            line.trim_start_matches('\t')
        } else {
            line
        };
        if line == name {
            return Some((&text[..at], &text[next..]));
        }
        at = next;
    }
    None
}

/// Whether each command of `script` only shows text, and none in a file.
fn only_shows_text(script: &str, pieces: &[(Piece, std::ops::Range<usize>)]) -> bool {
    let to_a_file = pieces
        .iter()
        .any(|(piece, span)| *piece == Piece::Redirect && script[span.clone()].contains('>'));
    let mut simple = pieces.split(|(piece, _)| *piece == Piece::Separator);
    !to_a_file
        && simple.all(|part| {
            part.first()
                .is_none_or(|(_, span)| SHOW_TEXT.contains(&&script[span.clone()]))
        })
}

/// The last part of the path `word`, and whether `word` has a blank, neither
/// looked for within an expansion.
fn last_part(word: &str) -> (&str, bool) {
    let bytes = word.as_bytes();
    let (mut i, mut from, mut blank) = (0, 0, false);
    while let Some(&b) = bytes.get(i) {
        match (b, bytes.get(i + 1)) {
            (b'$', Some(b'(')) => i = matching(bytes, i + 2, Some(b'('), b')'),
            (b'$', Some(b'{')) => i = matching(bytes, i + 2, Some(b'{'), b'}'),
            (b'`', _) => i = matching(bytes, i + 1, None, b'`'),
            (b'/', _) => from = i + 1,
            _ => blank |= b.is_ascii_whitespace(),
        }
        i += 1;
    }
    (&word[from..], blank)
}

/// The variable `name` begins with, empty for one such as `$@`; `None` for a
/// substitution.
fn variable(name: &str) -> Option<&str> {
    let name = name.strip_prefix('$')?;
    let name = name.strip_prefix('{').unwrap_or(name);
    let end = name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
    (!name.starts_with('(')).then(|| &name[..end.unwrap_or(name.len())])
}

/// One simple command of `script`, by its words and redirections.
fn in_simple(
    script: &str,
    pieces: &[(Piece, std::ops::Range<usize>)],
    mut fed: bool,
    depth: u8,
) -> bool {
    let Some(end) = pieces.last().map(|(_, span)| span.end) else {
        return false;
    };
    // The file a redirection names is no word of the command's.
    let mut file = false;
    let mut words = pieces.iter().filter_map(|(piece, span)| {
        let named = std::mem::replace(&mut file, *piece == Piece::Redirect);
        (*piece == Piece::Word && !named).then(|| (span.start, unquoted(&script[span.clone()])))
    });
    // Whether the word may be the value of an option of the word that runs the
    // rest.
    let mut value = false;
    while let Some((start, word)) = words.next() {
        if crate::shell::assignments::is_assignment(&word) {
            continue;
        }
        let (name, blank) = last_part(&word);
        let expands = !blank && name.starts_with(['$', '`']);
        let named_by = expands.then(|| variable(name)).flatten();
        if SHELLS.contains(&name) || named_by == Some("SHELL") {
            return in_shell(words.map(|(_, word)| word), fed, depth);
        }
        if expands {
            return match named_by {
                Some(variable) => !NAME_NO_AGENT.contains(&variable),
                // Alone it is a script, as `eval "$(ssh-agent)"` has.
                None => fed || words.next().is_some(),
            };
        }
        if name == "eval" {
            let script: Vec<String> = words.map(|(_, word)| word).collect();
            return in_script(&script.join(" "), fed, depth + 1);
        }
        // A script in a word, or a program's path.
        if blank && in_script(&word, fed, depth + 1) {
            return true;
        }
        if name.contains(char::is_whitespace) {
            return false;
        }
        // It gives its command words that nothing here says.
        fed |= name == "xargs";
        // Quoted, so one word to `detect` too.
        let agent = super::detect(name);
        if agent.kind() != crate::state::sessions::AgentKind::Other {
            return fed || agent.gives_a_prompt(&script[start..end]);
        }
        // `timeout 60`: no program's name begins with a digit.
        let of_the_runner = std::mem::take(&mut value)
            || RUN_THE_REST.contains(&name)
            || word.starts_with(|c: char| c.is_ascii_digit());
        if word.starts_with('-') {
            value = true;
        } else if !of_the_runner {
            return false;
        }
    }
    false
}

/// A shell started with `words`: whether the script of its `-c` does.
fn in_shell(mut words: impl Iterator<Item = String>, fed: bool, depth: u8) -> bool {
    let runs = |word: &String| {
        word.strip_prefix('-')
            .is_some_and(|flags| !flags.starts_with('-') && flags.contains('c'))
            || word == "--command"
    };
    if !words.any(|word| runs(&word)) {
        return false;
    }
    // An option after `-c` comes before the script.
    let script = words.find(|word| !word.starts_with(['-', '+']));
    let given: Vec<String> = words.collect();
    script.is_some_and(|script| in_script(&with_words(&script, &given), fed, depth + 1))
}

/// `script` with `given`, the words after it, in place of `$0`, `$1` and `$@`.
/// Without any, or where it may change them, it stays as it is: what `"$@"`
/// starts there can't be told.
fn with_words(script: &str, given: &[String]) -> String {
    if given.is_empty() || script.contains("shift") || script.contains("set --") {
        return script.to_owned();
    }
    let quoted = |word: &String| {
        shlex::try_quote(word).map_or_else(|_| word.clone(), std::borrow::Cow::into_owned)
    };
    let mut out = String::new();
    let mut rest = script;
    while let Some((before, after)) = rest.split_once('$') {
        out.push_str(before);
        let first = after.chars().next().map_or(0, char::len_utf8);
        let braced = after
            .strip_prefix('{')
            .and_then(|name| name.split_once('}'));
        let (name, mut then) = braced.unwrap_or_else(|| after.split_at(first));
        let words = match (name, name.parse::<usize>()) {
            ("@" | "*", _) => given[1..].iter().map(quoted).collect::<Vec<_>>().join(" "),
            (_, Ok(n)) => given.get(n).map_or_default(quoted),
            (_, Err(_)) => {
                out.push('$');
                rest = after;
                continue;
            }
        };
        // Quoted by themselves, so the quotes around them go.
        if out.ends_with('"')
            && let Some(unquoted) = then.strip_prefix('"')
        {
            out.pop();
            then = unquoted;
        }
        out.push_str(&words);
        rest = then;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::gives_an_agent_a_prompt;

    #[test]
    fn a_prompt_is_seen_wherever_the_command_line_starts_the_agent() {
        let missed: Vec<_> = [
            r#"cd api && claude "fix it""#,
            "cd api; exec /opt/bin/claude 'fix it'",
            r#"cd api && FOO=1 claude "fix it" || true"#,
            r#"sh -c 'claude "fix it"'"#,
            r#"/bin/bash -lc "cd api && agy 'fix it'""#,
            r#"bash -l -c 'exec claude -p "fix it"'"#,
            r#"zsh -c 'sh -c "claude fix"'"#,
            r#"env -u FOO BAR=1 claude "fix it""#,
            r#"nice -n 10 claude "fix it""#,
            r#"timeout 60 codex "fix it""#,
            "(cd api && zot fix)",
            "cd api\nclaude fix",
            "if true; then claude fix; fi",
            "eval 'claude fix'",
            "'/my programs/claude' fix",
            "cat notes | claude",
            "cat notes | (claude)",
            "cat notes | sh -c claude",
            "cd api && claude < notes",
            "> out claude fix",
            "cat notes | xargs claude",
            "cd api && claude $NOTES",
            "$SHELL -lc 'claude fix'",
            "exec ${SHELL:-/bin/sh} -c 'claude fix'",
            "sh -c '$AGENT fix'",
            "sh -c \"$SCRIPT\"",
            "cd api && $(which claude) fix",
            "eval 'claude /init'",
            "eval 'claude fix/it'",
            "eval 'cd /api &&' claude fix",
            "sh -c 'exec \"$@\"' _ claude \"don't stop\"",
            "sh -c 'exec ${0} ${1}' claude fix",
            "sh -c '$1 fix' _ claude",
            "sh -c 'shift; \"$@\"' _ api claude fix",
            "sh -c 'set -- claude \"$@\"; \"$@\"' _ fix",
            "sh -c 'eval \"$*\"' _ claude fix",
            "xargs -a notes sh -c 'claude \"$@\"' _",
            "sh -c \"cd api # don't wait\nclaude fix\"",
            "sh -c \"cat <<-'END' # don't\n\tdon't\n\tEND\nclaude fix\"",
            "sh -c \"cat <<A <<B\ndon't\nA\nit's\nB\nclaude fix\"",
            "sh <<EOF\nclaude fix\nEOF",
            "cat <<EOF | sh\nclaude fix\nEOF",
            "cat > run <<EOF\nclaude fix\nEOF\nsh run",
            "cat <<EOF\nno end\nclaude fix",
        ]
        .into_iter()
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    #[test]
    fn a_command_with_no_agent_or_no_prompt_gives_none() {
        let held: Vec<_> = [
            "",
            "zsh",
            "cat",
            "cd api && claude",
            "cd api && exec claude --model opus",
            "sh -c 'exec claude'",
            "sh -c 'cd api && codex -m o3'",
            r#"echo claude "fix it""#,
            "vim claude",
            "git commit -m 'claude fix it'",
            "make agent",
            "exec vim claude notes.md",
            "time grep claude notes.md",
            "nice -n 10 make claude",
            "cat notes > claude",
            "true || claude",
            "sh claude.sh",
            "claude-notes fix",
            "$SHELL",
            "exec ${SHELL:-/bin/sh} -l",
            "$SHELL -c 'claude'",
            "$EDITOR claude notes.md",
            "$HOME/bin/serve claude fix",
            "$(brew --prefix)/bin/serve claude fix",
            "eval \"$(ssh-agent -s)\"; claude",
            "sh -c 'exec \"$@\"' _ grep claude notes.md",
            "sh -c 'exec \"$0\" \"$@\"' claude",
            "sh -c \"echo $# # claude, don't\ntrue\"",
            "cat <<< 'claude fix'",
            "echo $((1 << 2))",
        ]
        .into_iter()
        .filter(|command| gives_an_agent_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    /// Commands a person may well run, none of which sends a prompt.
    #[test]
    fn a_command_that_sends_nothing_is_not_held() {
        use crate::test_programs::{sh_c, shows_the_date};
        let looping = sh_c(&shows_the_date());
        let held: Vec<_> = [
            "grep claude x | sh",
            "grep -r claude . | less",
            "tail -f claude.log | grep fix",
            "sh -c 'tail -f claude.log'",
            "watch -n 5 'pgrep claude'",
            "sh -c 'echo claude fix | cat'",
            looping.as_str(),
            "sh -c 'cat <<EOF\nclaude fix it\nEOF'",
            "sh -c 'which claude && claude --version'",
            "sh -c 'claude mcp list'",
            "sh -c 'exec claude --resume'",
            "sh -c 'exec claude --continue'",
            "sh -c 'exec claude 2>/tmp/err'",
            "env FOO=1 claude",
            "caffeinate -i claude",
            "sh -c 'claude; exec zsh'",
            "sh -c 'claude || true'",
        ]
        .into_iter()
        .filter(|command| super::command_gives_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    /// Shells in shells end: past what is read, it may give one.
    #[test]
    fn a_script_too_deep_to_read_may_give_one() {
        let deep = (0..9).fold("true".to_owned(), |script, _| {
            format!("sh -c {}", shlex::try_quote(&script).unwrap())
        });
        assert!(gives_an_agent_a_prompt(&deep));
    }
}
