//! An agent a command starts though it doesn't begin with one: `sh -c 'claude
//! "fix it"'`, `cat notes | claude -p`, `cd x && claude "fix it"`. Only what the
//! command line says is read. An agent that a script in a file, a substitution
//! or another program starts isn't seen, nor one in text piped to a shell.
//!
//! A program named by a variable may be an agent, so a command that starts one
//! counts as giving a prompt, but for `$SHELL`, `$EDITOR` and the like.

use super::shell_words::{
    Piece, count_read, matching, next_piece, piece_start, shell_pieces, unquoted,
};

/// Words that run the command after them, options and values of their own
/// between.
const RUN_THE_REST: &[&str] = &[
    "!",
    "{",
    "arch",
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
    "gtimeout",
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
/// quotes are no quotes of the shell's, and those documents. It goes through
/// `script` once.
fn without_text(script: &str) -> (String, Vec<&str>) {
    let (mut out, mut documents) = (String::new(), Vec::new());
    // The documents that begin at the end of this line: whether tabs may stand
    // before the last line, and what that line is.
    let mut begun: Vec<(bool, String)> = Vec::new();
    let mut lines = None;
    let (mut opens, mut tabs) = (false, false);
    // How far `script` is read, and how far it is in `out`.
    let (mut at, mut copied) = (0, 0);
    loop {
        let start = piece_start(script, at);
        // Before its words are read: a quote in it may have no end.
        if !opens && script[start..].starts_with('#') {
            out.push_str(&script[copied..start]);
            let comment = script[start..].find('\n');
            at = comment.map_or(script.len(), |end| start + end);
            count_read(at - start);
            copied = at;
            continue;
        }
        let Some((piece, span)) = next_piece(script, start) else {
            out.push_str(&script[copied..]);
            return (out, documents);
        };
        at = span.end;
        let text = &script[span];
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
            Piece::Separator if !begun.is_empty() && text.contains('\n') => {
                at = start + text.find('\n').map_or(text.len(), |end| end + 1);
                out.push_str(&script[copied..at]);
                let lines = lines.get_or_insert_with(|| Lines::of(script));
                for (tabs, name) in begun.drain(..) {
                    if let Some(last) = lines.next_that_is(at, tabs, &name) {
                        documents.push(&script[at..last.start]);
                        at = last.end;
                    }
                }
                (copied, opens) = (at, false);
            }
            Piece::Word | Piece::Separator => {}
        }
    }
}

/// Where each line of a script is, by what it says, as written and without the
/// tabs before it.
struct Lines<'a>(std::collections::HashMap<(bool, &'a str), Vec<std::ops::Range<usize>>>);

impl<'a> Lines<'a> {
    fn of(script: &'a str) -> Self {
        count_read(script.len());
        let mut lines = std::collections::HashMap::<_, Vec<_>>::new();
        let mut at = 0;
        for line in script.split_inclusive('\n') {
            let span = at..at + line.len();
            at = span.end;
            let line = line.trim_end_matches('\n');
            let without_tabs = line.trim_start_matches('\t');
            lines.entry((false, line)).or_default().push(span.clone());
            lines.entry((true, without_tabs)).or_default().push(span);
        }
        Self(lines)
    }

    /// The first line at `at` or after it that is `name`, `tabs` before it or
    /// not.
    fn next_that_is(&self, at: usize, tabs: bool, name: &str) -> Option<std::ops::Range<usize>> {
        let lines = self.0.get(&(tabs, name))?;
        let next = lines.partition_point(|line| line.start < at);
        lines.get(next).cloned()
    }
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
        // `function fix { claude "$1"; }`
        if name == "function" {
            words.next();
            continue;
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
    // An option after `-c` comes before the script.
    let mut runs = false;
    let script = loop {
        let Some(word) = words.next() else {
            return false;
        };
        if let Some(script) = word.strip_prefix("--command=") {
            break script.to_owned();
        }
        let flags = word.strip_prefix(['-', '+']);
        let Some(flags) = flags.filter(|flags| !flags.starts_with('-')) else {
            runs |= word == "--command";
            if runs && !word.starts_with("--") {
                break word;
            }
            continue;
        };
        runs |= word.starts_with('-') && flags.contains('c');
        // `-o pipefail`
        if flags.ends_with(['o', 'O']) {
            words.next();
        }
    };
    let given: Vec<String> = words.collect();
    in_script(&with_words(&script, &given), fed, depth + 1)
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

    /// A word that expands may be the program or come before it.
    #[test]
    fn an_agent_a_word_that_expands_may_start_is_held() {
        let missed: Vec<_> = [
            r#"env $(cat .env | xargs) claude "fix it""#,
            r#"sudo $OPTS claude "fix it""#,
            "timeout $T claude fix",
            r#"sudo $OPTS sh -c 'claude "fix it"'"#,
            "$RUN claude fix",
            "$RUN start claude fix",
            r#"$TOOL "fix it""#,
            r#"$TOOL --print "fix it""#,
            "$MY_CLAUDE fix",
            "${AGENT:-x} fix",
            "exec $agent",
            "TOOL=claude; $TOOL fix",
            "for t in claude codex; do $t fix; done",
            "`which codex` fix",
            "$(command -v agy) --mode plan fix",
        ]
        .into_iter()
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    #[test]
    fn a_word_that_expands_in_a_line_that_names_no_agent_holds_nothing() {
        let held: Vec<_> = [
            "env $(cat .env | xargs) npm run dev",
            "env $(cat .env) npm run dev",
            "env $(grep -v '^#' .env | xargs) python app.py",
            "sudo $OPTS docker compose up",
            "timeout $T make",
            "timeout $T sh -c 'cd api && make dev'",
            "$PYTHON run.py",
            "$PYTHON -m http.server 8000",
            "$PYTHON -c 'import app; app.run()'",
            "$(which python3) app.py",
            "`which node` server.js",
            "$(cd ~/.claude/api && npm bin) start",
            "sh -c \"$SCRIPT\"",
            "$TOOLAGENTS run",
            "tail -f log | $FILTER",
            "perl <<'EOF'\n$x = 1;\nprint $x;\nEOF",
            // An agent, given nothing.
            "env $(cat .env | xargs) claude",
            "sudo $OPTS claude --model opus",
        ]
        .into_iter()
        .filter(|command| gives_an_agent_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    #[test]
    fn a_script_in_dollar_quotes_is_read() {
        for command in [
            r"bash -c $'cd api\nclaude fix'",
            r"bash -c $'claude \'fix it\''",
            r"bash -c $'\x63laude fix'",
            r"$'claude' fix",
        ] {
            assert!(gives_an_agent_a_prompt(command), "{command}");
        }
        for command in [
            r"bash -c $'npm run dev\n'",
            r"bash -c $'cd api\nnpm run dev'",
            r"bash -c $'claude'",
        ] {
            assert!(!gives_an_agent_a_prompt(command), "{command}");
        }
    }

    #[test]
    fn a_function_a_quoted_parenthesis_and_a_late_script_hide_no_agent() {
        let missed: Vec<_> = [
            r#"bash -c 'function f { claude "$1"; }; f fix'"#,
            r#"sh -c 'x=$(echo ")"); claude "fix it"'"#,
            r#"sh -c 'x=$(echo "\")"); claude "fix it"'"#,
            r#"bash -c -o pipefail 'claude "fix it"'"#,
            r#"bash -ceuo pipefail 'claude "fix it"'"#,
            r#"gtimeout 9 claude "fix it""#,
            r#"arch -arm64 claude "fix it""#,
            "fish --command='claude fix'",
        ]
        .into_iter()
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    /// Twice the text takes about twice the reading: the square of it takes
    /// four times.
    #[test]
    fn a_long_command_is_read_a_fixed_number_of_times() {
        use crate::agent::shell_words::READ;
        let read = |script: &str| {
            READ.set(0);
            assert!(!super::command_gives_a_prompt(script), "premise");
            READ.get()
        };
        let shapes: [(&str, fn(usize) -> String); 6] = [
            ("comments", |n| "# x\n".repeat(n)),
            ("commands with comments", |n| "make x # don't\n".repeat(n)),
            ("here-documents", |n| "cat <<A\nx\nA\n".repeat(n)),
            ("here-documents with tabs", |n| {
                "cat <<-A\n\tx\n\tA\n".repeat(n)
            }),
            ("here-documents with no end", |n| "cat <<A\n".repeat(n)),
            ("here-documents with no end, each its own", |n| {
                (0..n).map(|i| format!("cat <<A{i:05}\n")).collect()
            }),
        ];
        let mut squared = Vec::new();
        for (what, shape) in shapes {
            let (once, twice) = (read(&shape(300)), read(&shape(600)));
            assert!(once >= shape(300).len(), "{what}: {once} isn't counted");
            if twice > once * 5 / 2 {
                squared.push(format!("{what}: {once}, then {twice}"));
            }
        }
        assert!(squared.is_empty(), "{squared:#?}");
    }

    /// Every cut of odd text is read to its end.
    #[test]
    fn no_cut_of_odd_text_panics() {
        let odd = "sh -c 'é \\é $'\\é\\x' ${é} $1é \"$@\" `é` $(é \") <<-é\n\té\0\né # é' 日 '本\n#é\n<<'é'\né\n${";
        let cuts = || (0..=odd.len()).filter(|at| odd.is_char_boundary(*at));
        for from in cuts() {
            for to in cuts().filter(|to| *to >= from) {
                let cut = &odd[from..to];
                let _ = super::command_gives_a_prompt(cut);
                let _ = super::command_gives_a_prompt(&format!("sh -c $'{cut}' é 日"));
                let _ = super::command_gives_a_prompt(&format!("eval \"{cut}\""));
            }
        }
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
