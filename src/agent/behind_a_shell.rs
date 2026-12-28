//! An agent a command starts though it doesn't begin with one: `sh -c 'claude
//! "fix it"'`, `cat notes | claude -p`, `cd x && claude "fix it"`. Only what the command line
//! says is read. An agent that a script, a substitution or another program starts
//! isn't seen.

use super::resume::{Piece, shell_pieces, unquoted};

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
    let pieces = shell_pieces(script);
    // Whether the command before writes to this one.
    let mut piped = false;
    let mut simple = pieces.split_inclusive(|(piece, _)| *piece == Piece::Separator);
    simple.any(|part| {
        let (last, words) = part.split_last().expect("a split has a piece");
        let ends = last.0 == Piece::Separator;
        let words = if ends { words } else { part };
        let gives = in_simple(script, words, fed || piped, depth);
        let ended_by = if ends { &script[last.1.clone()] } else { "" };
        // `(` after a pipe opens what it writes to.
        piped = ended_by.replace("||", "").contains('|')
            || (piped && words.is_empty() && ended_by.chars().all(|c| c == '('));
        gives
    })
}

/// One simple command of `script`, by its words and redirections.
fn in_simple(
    script: &str,
    pieces: &[(Piece, std::ops::Range<usize>)],
    fed: bool,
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
        let name = word.rsplit('/').next().unwrap_or_default();
        // `eval 'claude "fix it"'`: a script in a word.
        if name.contains(char::is_whitespace) {
            return in_script(&word, fed, depth + 1);
        }
        if SHELLS.contains(&name) {
            return in_shell(words.map(|(_, word)| word), fed, depth);
        }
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
    // An option after `-c` comes before the script.
    words.any(|word| runs(&word))
        && (words.find(|word| !word.starts_with(['-', '+'])))
            .is_some_and(|script| in_script(&script, fed, depth + 1))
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
        let held: Vec<_> = [
            "grep claude x | sh",
            "grep -r claude . | less",
            "tail -f claude.log | grep fix",
            "sh -c 'tail -f claude.log'",
            "watch -n 5 'pgrep claude'",
            "sh -c 'echo claude fix | cat'",
            "sh -c 'while true; do date; sleep 5; done'",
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
