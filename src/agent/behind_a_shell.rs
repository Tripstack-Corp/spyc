//! An agent a command starts though it doesn't begin with one: `sh -c 'claude
//! "fix it"'`, `cat notes | claude -p`, `cd x && claude "fix it"`. Only what the
//! command line says is read. An agent that a script in a file, a substitution
//! or another program starts isn't seen, nor one in text piped to a shell.
//!
//! A program that is a variable or a substitution may be an agent, but is far
//! more often a dev server's `$PYTHON run.py`. A command that starts one counts
//! as giving a prompt only where its words give a reason to ([`in_simple`]).

use super::shell_words::{
    Piece, count_read, expansion_end, loses_its_place, next_piece, piece_start, shell_pieces,
    unquoted,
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
/// Words that open a group of commands or a loop, and those that close one.
const OPEN_A_GROUP: &[&str] = &["{", "case", "for", "if", "until", "while"];
const CLOSE_A_GROUP: &[&str] = &["}", "done", "esac", "fi"];
/// Options whose value is code, with a shell, Python and Node.
const TAKE_CODE: &[&str] = &["-c", "-e", "-lc", "-uc", "-pe"];
/// How far `sh -c` in `sh -c` is read. Past it a script may do anything.
const DEEPEST: u8 = 8;

/// What a command line sends an agent once it is started, by its words.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sends {
    /// Nothing that spyc has a reason to think of.
    Nothing,
    /// A prompt, if what it starts is an agent: spyc can't tell.
    Unsure,
    /// A prompt, or a job it runs once, to an agent it names.
    Prompt,
}

impl Sends {
    /// The same where what sends it is only `guessed` to be a program.
    fn told(self, guessed: bool) -> Self {
        if guessed && self == Self::Prompt {
            Self::Unsure
        } else {
            self
        }
    }
}

/// Where a script stands.
#[derive(Clone, Copy)]
struct Within {
    /// Whether something writes to it.
    fed: bool,
    /// How many shells it is in.
    depth: u8,
    /// Whether it, or a script around it, names an agent.
    names: bool,
}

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
    sends(command) != Sends::Nothing
}

/// Whether `command` may give a prompt to what it starts, and spyc can't tell
/// whether that is an agent.
pub fn cant_tell_what_it_starts(command: &str) -> bool {
    super::detect(command).kind() == crate::state::sessions::AgentKind::Other
        && sends(command) == Sends::Unsure
}

fn sends(command: &str) -> Sends {
    let within = Within {
        fed: false,
        depth: 0,
        names: false,
    };
    in_script(command, within)
}

/// What `script` sends, standing `within`.
fn in_script(script: &str, mut within: Within) -> Sends {
    if within.depth == DEEPEST {
        return Sends::Unsure;
    }
    within.names |= names_an_agent(script);
    let (script, documents) = without_text(script);
    let script = script.as_str();
    let pieces = shell_pieces(script);
    // Whether the command before writes to this one.
    let mut piped = false;
    // Whether a group is open that something writes to, and where the last one
    // that reads a file ends: what is before that may be in it.
    let (mut group, read_to) = (false, group_that_reads(script, &pieces));
    let simple = pieces.split_inclusive(|(piece, _)| *piece == Piece::Separator);
    let sends = simple.map(|part| {
        let (last, words) = part.split_last().expect("a split has a piece");
        let ends = last.0 == Piece::Separator;
        let words = if ends { words } else { part };
        let first = words.first().map_or("", |(_, span)| &script[span.clone()]);
        group =
            (group || (piped && OPEN_A_GROUP.contains(&first))) && !CLOSE_A_GROUP.contains(&first);
        let fed = within.fed || piped || group || last.1.end <= read_to;
        let sends = in_simple(script, words, Within { fed, ..within });
        let ended_by = if ends { &script[last.1.clone()] } else { "" };
        // `(` after a pipe opens what it writes to.
        piped = ended_by.replace("||", "").contains('|')
            || (piped && words.is_empty() && ended_by.chars().all(|c| c == '('));
        group = (group && !ended_by.contains(')')) || (piped && ended_by.ends_with('('));
        sends
    });
    let mut sends = sends.max().unwrap_or(Sends::Nothing);
    // An agent may stand in what was read wrongly.
    if (within.names || is_named_for_an_agent(script)) && loses_its_place(script) {
        sends = sends.max(Sends::Unsure);
    }
    // A shell may be what reads a here-document, or run the file it goes to.
    if only_shows_text(script, &pieces) {
        return sends;
    }
    let inner = Within {
        fed: false,
        ..within.deeper()
    };
    let documents = documents.iter().map(|document| in_script(document, inner));
    documents.fold(sends, Sends::max)
}

/// Where the last group or loop of `script` that reads a file ends, as
/// `(cd api && claude) < notes` does; 0 without one.
fn group_that_reads(script: &str, pieces: &[(Piece, std::ops::Range<usize>)]) -> usize {
    let (mut end, mut closed) = (0, false);
    for part in pieces.split_inclusive(|(piece, _)| *piece == Piece::Separator) {
        let (first, last) = (&part[0], &part[part.len() - 1]);
        let closes = CLOSE_A_GROUP.contains(&&script[first.1.clone()])
            || (closed && first.0 == Piece::Redirect);
        let reads = |(piece, span): &(Piece, std::ops::Range<usize>)| {
            *piece == Piece::Redirect && script[span.clone()].contains('<')
        };
        if closes && part.iter().any(reads) {
            end = first.1.start;
        }
        closed = last.0 == Piece::Separator && script[last.1.clone()].ends_with(')');
    }
    end
}

impl Within {
    /// In a script within this one.
    const fn deeper(self) -> Self {
        Self {
            depth: self.depth + 1,
            ..self
        }
    }
}

/// Whether `text` has an agent's name as a word, or at the end of a path.
fn names_an_agent(text: &str) -> bool {
    let between = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    text.split_inclusive(between).any(|word| {
        // `${TOOL:-claude}`
        let name = word.trim_end_matches(between).trim_start_matches('-');
        !word.ends_with('/') && super::REGISTRY.iter().any(|agent| agent.binary() == name)
    })
}

/// Whether `variable` has an agent's name in it, or `agent`, in capitals or not.
fn is_named_for_an_agent(variable: &str) -> bool {
    let variable = variable.to_ascii_lowercase();
    let mut names = super::REGISTRY.iter().map(|agent| agent.binary());
    variable.contains("agent") || names.any(|name| variable.contains(name))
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
                for (tabs, name) in std::mem::take(&mut begun) {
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
        if let Some(end) = expansion_end(word, i) {
            i = end;
        } else if b == b'/' {
            from = i + 1;
        } else {
            blank |= b.is_ascii_whitespace();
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

/// What one simple command of `script` sends, by its words and redirections.
///
/// A word that expands where the program goes may be the program, or come
/// before it, as in `env $(cat .env) npm run dev`. So the words after it are
/// read too, and it counts as an agent only for a reason: its own name, an
/// agent named anywhere in the line, or text with a blank as the first thing
/// it is given.
fn in_simple(
    script: &str,
    pieces: &[(Piece, std::ops::Range<usize>)],
    mut within: Within,
) -> Sends {
    let Some(end) = pieces.last().map(|(_, span)| span.end) else {
        return Sends::Nothing;
    };
    // The file a redirection names is no word of the command's.
    let mut file = false;
    let mut words = pieces.iter().filter_map(|(piece, span)| {
        let named = std::mem::replace(&mut file, *piece == Piece::Redirect);
        (*piece == Piece::Word && !named).then(|| (span.start, unquoted(&script[span.clone()])))
    });
    // The option before the word, whose value the word may be.
    let mut option: Option<String> = None;
    // Whether `command` and options of its own are what was read last.
    let mut of_command = false;
    // Whether a word that expands came where the program goes, and one of them
    // is a variable; whether anything is given to it.
    let (mut unknown, mut variables, mut given) = (false, false, false);
    // Whether a word read past may have been the program, so that what comes
    // after may be no program.
    let mut guessed = false;
    while let Some((start, word)) = words.next() {
        given |= unknown;
        // One with quotes in its quotes has them still: `"$(cat "my env")"`.
        if crate::shell::assignments::is_assignment(word.trim_start_matches('"')) {
            continue;
        }
        let (name, blank) = last_part(&word);
        let name = name.trim_start_matches('"');
        let expands = !blank && name.starts_with(['$', '`']);
        let named_by = expands.then(|| variable(name)).flatten();
        if SHELLS.contains(&name) || named_by == Some("SHELL") {
            return in_shell(words.map(|(_, word)| word), within).told(guessed);
        }
        if expands {
            match named_by {
                Some(variable) if is_named_for_an_agent(variable) => return Sends::Unsure,
                Some(variable) if NAME_NO_AGENT.contains(&variable) => break,
                _ => {}
            }
            (unknown, guessed, option) = (true, true, None);
            variables |= named_by.is_some();
            continue;
        }
        if name == "eval" {
            let script: Vec<String> = words.map(|(_, word)| word).collect();
            return in_script(&script.join(" "), within.deeper()).told(guessed);
        }
        // `function fix { claude "$1"; }`
        if name == "function" {
            words.next();
            continue;
        }
        let before = option.take();
        if blank {
            // `$PYTHON -c 'import app'` is given code.
            let code = (before.as_deref()).is_some_and(|option| TAKE_CODE.contains(&option));
            if unknown && !code {
                return Sends::Unsure;
            }
            // A script in a word, or a program's path.
            let sends = in_script(&word, within.deeper());
            if sends != Sends::Nothing {
                return sends.told(guessed);
            }
        }
        if name.contains(char::is_whitespace) {
            // `sudo -p "Password: " claude fix`. What follows code is given to
            // it, and it may start an agent it is given.
            if before.is_none() || unknown {
                break;
            }
            guessed = true;
            continue;
        }
        // `command -v claude codex` says where they are.
        if of_command && word.starts_with('-') && word.ends_with(['v', 'V']) {
            break;
        }
        of_command = if word.starts_with('-') {
            of_command
        } else {
            before.is_none() && word == "command"
        };
        // It gives its command words that nothing here says.
        within.fed |= name == "xargs";
        // Quoted, so one word to `detect` too.
        let agent = super::detect(name);
        if agent.kind() != crate::state::sessions::AgentKind::Other {
            let gives = within.fed || agent.gives_a_prompt(&script[start..end]);
            let sends = if gives { Sends::Prompt } else { Sends::Nothing };
            return sends.told(guessed);
        }
        // `timeout 60`: no program's name begins with a digit.
        let runs_the_rest =
            RUN_THE_REST.contains(&name) || word.starts_with(|c: char| c.is_ascii_digit());
        if word.starts_with('-') {
            option = Some(word);
        } else if !runs_the_rest {
            if before.is_none() {
                break;
            }
            guessed = true;
        }
    }
    let reads = pieces
        .iter()
        .any(|(piece, span)| *piece == Piece::Redirect && script[span.clone()].contains('<'));
    // Alone, a substitution is a script, as `eval "$(ssh-agent)"` has.
    let alone = !(variables || given || reads || within.fed);
    if unknown && within.names && !alone {
        Sends::Unsure
    } else {
        Sends::Nothing
    }
}

/// What a shell started with `words` sends: what the script of its `-c` does.
fn in_shell(mut words: impl Iterator<Item = String>, within: Within) -> Sends {
    // An option after `-c` comes before the script.
    let mut runs = false;
    let script = loop {
        let Some(word) = words.next() else {
            return Sends::Nothing;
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
    in_script(&with_words(&script, &given), within.deeper())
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

/// Whether all that `command` does is start an agent, once it has gone to a
/// directory or set variables: `cd api && exec claude`, `env A=1 codex`, `sh -c
/// claude`. A substitution may run anything, and so may a program spyc doesn't
/// know, so a line with either does more.
pub fn only_starts_an_agent(command: &str) -> bool {
    starts_an_agent_alone(command, 0)
}

/// Words that start the program after them and do nothing else.
const ONLY_START_THE_REST: &[&str] = &["command", "env", "exec"];
/// Commands that change only the shell that runs them.
const CHANGE_THE_SHELL: &[&str] = &["cd", "export"];

fn starts_an_agent_alone(script: &str, depth: u8) -> bool {
    if depth == DEEPEST || script.contains('`') || script.contains("$(") {
        return false;
    }
    let pieces = shell_pieces(script);
    let only_joined = pieces.iter().all(|(piece, span)| match piece {
        Piece::Word => true,
        Piece::Redirect => false,
        Piece::Separator => matches!(script[span.clone()].trim(), "&&" | ";"),
    });
    let mut commands: Vec<Vec<String>> = pieces
        .split(|(piece, _)| *piece == Piece::Separator)
        .filter(|words| !words.is_empty())
        .map(|words| {
            words
                .iter()
                .map(|(_, w)| unquoted(&script[w.clone()]))
                .collect()
        })
        .collect();
    let Some(last) = commands.pop().filter(|_| only_joined) else {
        return false;
    };
    let assigns = |word: &String| crate::shell::assignments::is_assignment(word);
    let changes_the_shell = |words: &Vec<String>| {
        CHANGE_THE_SHELL.contains(&words[0].as_str()) || words.iter().all(assigns)
    };
    let starts_the_rest = |w: &String| assigns(w) || ONLY_START_THE_REST.contains(&w.as_str());
    let mut words = last.iter().skip_while(|w| starts_the_rest(w));
    let program = words.next().map_or("", |word| last_part(word).0);
    let starts_one = if SHELLS.contains(&program) {
        // `-ilc SCRIPT`, and nothing after it.
        let given: Vec<&str> = words.map(String::as_str).collect();
        given.split_last().is_some_and(|(script, options)| {
            let plain = |o: &&str| {
                (o.strip_prefix('-')).is_some_and(|o| o.chars().all(|c| "cil".contains(c)))
            };
            options.last().is_some_and(|option| option.ends_with('c'))
                && options.iter().all(plain)
                && starts_an_agent_alone(script, depth + 1)
        })
    } else {
        super::detect(program).kind() != crate::state::sessions::AgentKind::Other
    };
    starts_one && commands.iter().all(changes_the_shell)
}

#[cfg(test)]
mod tests {
    use super::{gives_an_agent_a_prompt, only_starts_an_agent};

    /// What a restore may start again as it does an agent (#2788): nothing on the
    /// line but the agent does any work.
    #[test]
    fn a_line_only_starts_an_agent_where_nothing_else_on_it_does_work() {
        for alone in [
            "claude",
            "cd api && claude",
            "cd \"my api\"; exec /opt/bin/claude --model opus",
            "cd ~/src/api && FOO=1 codex -m o3;",
            "export A=1 && cd $HOME/api && agy",
            "A=1; claude",
            "env A=1 B=2 claude",
            "sh -c 'exec claude'",
            "/bin/zsh -ilc 'cd api && claude'",
            "bash -l -c claude",
        ] {
            assert!(only_starts_an_agent(alone), "{alone:?}");
        }
        for more in [
            "",
            "zsh",
            "cat",
            "npm run dev",
            "make deploy && claude",
            "claude && make deploy",
            "claude; make deploy",
            "cd api && make deploy; claude",
            "cd api || claude",
            "make deploy & claude",
            "cat notes | claude",
            "claude > out",
            "cd $(make deploy) && claude",
            "A=`make deploy` claude",
            "cd api && $(make deploy) && claude",
            "cd api\nmake deploy\nclaude",
            "sh -c 'make deploy; claude'",
            "sh -c 'exec \"$@\"' _ claude",
            "sh claude",
            "bash -xc claude",
            "command -v claude",
            "vim claude",
            "./start-claude",
            "$AGENT",
        ] {
            assert!(!only_starts_an_agent(more), "{more:?}");
        }
    }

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
            "$myAgent fix",
            "$AGENTCMD fix",
            "$CLAUDE1 fix",
            "${myCodexBin} fix",
            "$TOOLAGENTS run",
            "${TOOL:-claude} fix",
            // Code is given the words after it.
            r#"$BASH -c '"$0" "fix it"' claude"#,
            r#"$BASH -lc '"$0" "fix it"' claude"#,
            r#"$TOOL -pc "fix it""#,
            "TOOL=claude; $TOOL fix",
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

    /// The lines of a here-document in a substitution are text: an apostrophe
    /// in them quotes nothing.
    #[test]
    fn an_apostrophe_in_a_substituted_here_document_hides_no_agent() {
        let missed: Vec<_> = [
            "N=$(cat <<'EOF'\ndon't stop\nEOF\n); claude 'fix it'",
            "N=$(cat <<EOF\ndon't stop\nEOF\n)\nclaude \"$N\" --allowedTools 'Edit'",
        ]
        .into_iter()
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    /// Each has one quote that is only text, so one that is read as a quote
    /// hides what follows it.
    #[test]
    fn a_quote_that_is_only_text_in_a_substitution_hides_no_agent() {
        let missed: Vec<_> = [
            "$(cat <<-EOF\n\tdon't\n\tEOF\n)",
            "$(cat <<- 'E F'\n\tdon't\n\tE F\n)",
            "$(cat <<\"EOF\"\nsay \"hi\nEOF\n)",
            "$(cat <<\\EOF\ndon't\nEOF\n)",
            "$(cat <<A - <<'B'\nfine\nA\ndon't )\nB\n)",
            "$(cat <<A\nA B\ndon't\nA\n)",
            "$(cat <<EOF | tr a b\ndon't\nEOF\n)",
            "$(cat a # don't\n)",
            "$(# don't\ncat a)",
            "$(cat a;# don't\n)",
            "$(cat a \\\n# don't\n)",
            "$(cat \"$(cat <<EOF\ndon't\nEOF\n)\")",
            "$(echo \"$(echo \"a)b'\")\")",
            r"$(echo $'don\'t')",
            "$(cat <<<it; echo $((1 << 2)) # don't\n)",
        ]
        .into_iter()
        .flat_map(|text| {
            [
                format!("N={text}; claude 'fix it'"),
                format!("N=\"{text}\"; claude 'fix it'"),
            ]
        })
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    /// Where spyc can't tell the end of a substitution, an agent named in the
    /// line may be given a prompt.
    #[test]
    fn an_agent_in_a_line_spyc_loses_its_place_in_is_held() {
        let deep = format!("N={}{}", "$(echo ".repeat(99), ")".repeat(99));
        let lost = [
            "N=$(cat <<EOF\ndon't\nEOF)",
            "N=$(cat <<EOF)\ndon't\nEOF\n",
            "N=$((cat <<EOF\ndon't\nEOF\n) | cat)",
            "N=$((echo a # don't\n) | cat)",
            "N=\"$(case a in a) echo \"it's\";; esac)\"",
            "N=\"$(echo ${x%)*} \"it's\")\"",
            deep.as_str(),
        ];
        let (mut missed, mut held) = (Vec::new(), Vec::new());
        for line in lost {
            let agents = ["claude 'fix it'", "$MY_AGENT 'fix it'"];
            let agents = agents.map(|agent| format!("{line}; {agent}"));
            missed.extend(agents.into_iter().filter(|c| !gives_an_agent_a_prompt(c)));
            let harmless = format!("{line}; npm run dev");
            // Its lines are read as commands, and a quote in them has no end.
            let after = line.contains("<<EOF)");
            held.extend((!after && gives_an_agent_a_prompt(&harmless)).then_some(harmless));
        }
        assert!(missed.is_empty(), "{missed:#?}");
        assert!(held.is_empty(), "{held:#?}");
    }

    /// A shift is no here-document, and a `#` in a word no comment.
    #[test]
    fn what_only_looks_like_text_in_a_substitution_holds_nothing() {
        let held: Vec<_> = [
            "N=$((1 << 2)); claude",
            "N=$(echo $((1<<2))); claude",
            "N=$(echo $(( 1 << N )) a#b ${#N} $#); claude --model opus",
            "N=$(cat <<<'a b'); claude",
            "N=$(cat <<EOF\nclaude don't\nEOF\n); claude",
            "N=$(echo ${x:-$(echo a)} ${x#a} ${x//\\'/}); claude",
        ]
        .into_iter()
        .filter(|command| gives_an_agent_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    /// `command -v` says where programs are.
    #[test]
    fn asking_where_agents_are_starts_none() {
        let held: Vec<_> = [
            "sh -c 'command -v claude codex; exec npm run dev'",
            "command -V claude codex",
            "command -pv claude codex",
            "command -p -v claude codex > /dev/null && npm run dev",
        ]
        .into_iter()
        .filter(|command| gives_an_agent_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
        for command in [
            "command claude fix",
            "command -p claude fix",
            "command -v claude codex && claude fix",
            "sudo -u command -v claude fix",
        ] {
            assert!(gives_an_agent_a_prompt(command), "{command}");
        }
    }

    #[test]
    fn an_options_value_with_a_blank_hides_no_agent() {
        let missed: Vec<_> = [
            r#"env -C "$HOME/My Projects" claude "fix it""#,
            r#"bash -c 'exec -a "my claude" claude "fix it"'"#,
            r#"sudo -p "Password: " claude "fix it""#,
            r#"script -q "my log" claude "fix it""#,
            r#"env "$(cat "my env")" claude "fix it""#,
            r#"env "TOKEN=$(op read "op://my vault/x")" claude "fix it""#,
        ]
        .into_iter()
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
    }

    #[test]
    fn a_substituted_agent_that_reads_a_file_is_given_a_prompt() {
        for command in [
            "$(which claude) < notes",
            "$(which claude) <<< 'fix it'",
            "\"$(which \"claude\")\" < notes",
            "\"$(which \"my claude\")\" fix",
        ] {
            assert!(gives_an_agent_a_prompt(command), "{command}");
        }
    }

    /// An agent in a group reads what the group is given.
    #[test]
    fn an_agent_in_a_group_that_reads_a_file_is_given_a_prompt() {
        let dates = crate::test_programs::shows_the_date();
        let in_a_loop = format!("{} < notes", dates.replace("date", "claude"));
        let before_it = format!("{dates} < notes; claude");
        let piped = dates.replacen("while", "cat notes | while", 1);
        let after_a_pipe = format!("{piped}; claude");
        let in_a_pipe = piped.replace("date", "claude");
        let missed: Vec<_> = [
            "(cd api && claude) < notes",
            "(cd api && claude; true) < notes",
            "((cd api && claude) ) < notes",
            "(cd api && claude) <<< 'fix it'",
            "(cd api && claude) <<EOF\nfix it\nEOF",
            "{ claude; } < notes",
            "{ cd api; claude; } 2> log < notes",
            "if true; then claude; fi < notes",
            in_a_loop.as_str(),
            in_a_pipe.as_str(),
            "sh -c '(cd api && claude) < notes'",
            "cat notes | (cd api && claude)",
            "cat notes |(cd api; claude; true)",
            "cat notes | { cd api; claude; }",
            "cat notes | if true; then claude; fi",
        ]
        .into_iter()
        .filter(|command| !gives_an_agent_a_prompt(command))
        .collect();
        assert!(missed.is_empty(), "{missed:#?}");
        let held: Vec<_> = [
            "(cd api && claude) > log",
            "{ claude; } 2> log",
            "{ sort; } < notes; claude",
            "(cd api && sort) < notes; claude",
            before_it.as_str(),
            "sort < notes; (cd api && claude)",
            "cat notes | (cd api && sort); claude",
            after_a_pipe.as_str(),
        ]
        .into_iter()
        .filter(|command| gives_an_agent_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    /// `-lc` and `-uc` take code as `-c` does.
    #[test]
    fn code_after_a_bundled_option_holds_nothing() {
        let held: Vec<_> = [
            "$BASH -lc 'npm run dev'",
            "$PYTHON -uc 'import app; app.run()'",
            "$NODE -pe '1 + 1'",
        ]
        .into_iter()
        .filter(|command| gives_an_agent_a_prompt(command))
        .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    /// A kind of long command, and one of so many lines.
    type Shape = (&'static str, fn(usize) -> String);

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
        let shapes: [Shape; 11] = [
            ("here-documents in a substitution", |n| {
                ["N=$(\n", &"cat <<A\ndon't\nA\n".repeat(n), ")"].concat()
            }),
            ("substitutions with a here-document", |n| {
                "N=$(cat <<A\ndon't\nA\n)\n".repeat(n)
            }),
            ("substitutions with one that has no end", |n| {
                "N=$(cat <<A\n)\n".repeat(n)
            }),
            ("here-documents with no end in a substitution", |n| {
                ["N=$(\n", &"cat <<A\n".repeat(n), ")"].concat()
            }),
            ("substitutions with no end, in quotes", |n| {
                "\"$(a ".repeat(n)
            }),
            ("comments", |n| "# x\n".repeat(n)),
            ("commands with comments", |n| "make x # don't\n".repeat(n)),
            ("here-documents", |n| "cat <<A\nx\nA\n".repeat(n)),
            ("here-documents with tabs", |n| {
                "cat <<-A\n\tx\n\tA\n".repeat(n)
            }),
            ("here-documents with no end", |n| "cat <<A\n".repeat(n)),
            ("here-documents with no end, each its own", |n| {
                let line = |i: usize| ["cat <<A", &(1_000 + i).to_string(), "\n"].concat();
                (0..n).map(line).collect()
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
