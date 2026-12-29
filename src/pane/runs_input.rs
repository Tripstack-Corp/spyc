//! Whether what a tab's command starts runs the lines it reads, as a shell at
//! its prompt does, so that a paste into it may have to wait for paste marks
//! ([`super::held_paste`]).
//!
//! The command is read as the shell reads it, by words: past what comes in
//! front of a program (`exec`, `env`, `sudo`, `cd … &&`), into the shell that a
//! program starts for the user elsewhere (`ssh`, `su`, `docker exec`), and
//! into the command a shell is given (`sh -c 'exec zsh'`). An agent counts: it
//! takes each line as a prompt.
//!
//! These are lists of names, and no list has them all. A program that isn't on
//! one, or a line too odd to read (an open quote), is taken for a program that
//! runs nothing: its paste goes at once, marked if it has asked for marks by
//! then, as any terminal sends it. So lines pasted into a shell behind a
//! wrapper that spyc doesn't know still run one by one, and so they do at the
//! prompt of an interpreter (`python3`, `psql`). A command wrongly taken for a
//! shell costs less: its paste waits, the tab's line says so, and one chord
//! sends it.

use crate::shell::assignments::is_assignment;

/// The shells, by file name.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "csh", "tcsh", "ash", "yash", "rbash",
    "rzsh", "rksh", "nu", "elvish", "xonsh", "pwsh",
];

/// A program that runs another, the words after its own options.
struct Wrapper {
    name: &'static str,
    /// Its options whose value is the next word.
    valued: &'static [&'static str],
    /// Its options that start a shell when no command follows.
    shell: &'static [&'static str],
    /// The words of its own before the command, such as a time limit.
    own_words: usize,
}

impl Wrapper {
    /// Whether `word`, one of its options or several short ones in one, starts
    /// a shell, and whether the next word is its value.
    fn option(&self, word: &str) -> (bool, bool) {
        let is = |options: &[&str], option: &str| options.contains(&option);
        // Only those that start a shell are written several in one: `sudo -iu`.
        if self.shell.is_empty() || word.starts_with("--") {
            return (is(self.shell, word), is(self.valued, word));
        }
        let mut starts = false;
        for (at, letter) in word.char_indices().skip(1) {
            let option = format!("-{letter}");
            starts |= is(self.shell, &option);
            if is(self.valued, &option) {
                return (starts, at + letter.len_utf8() == word.len());
            }
        }
        (starts, false)
    }
}

const fn plain(name: &'static str, valued: &'static [&'static str]) -> Wrapper {
    Wrapper {
        name,
        valued,
        shell: &[],
        own_words: 0,
    }
}

const WRAPPERS: &[Wrapper] = &[
    plain("exec", &["-a"]),
    plain("command", &[]),
    plain("env", &["-u", "--unset", "-C", "--chdir", "-P"]),
    plain("nice", &["-n", "--adjustment"]),
    plain("nohup", &[]),
    plain("setsid", &[]),
    plain("time", &["-o", "-f"]),
    plain("arch", &["-arch", "-e", "-d"]),
    plain("caffeinate", &["-t", "-w"]),
    plain("stdbuf", &["-i", "-o", "-e"]),
    plain("ionice", &["-c", "-n"]),
    plain("ssh-agent", &["-a", "-t", "-E"]),
    Wrapper {
        name: "timeout",
        valued: &["-s", "--signal", "-k", "--kill-after"],
        shell: &[],
        own_words: 1,
    },
    Wrapper {
        name: "sudo",
        valued: &[
            "-u", "--user", "-g", "--group", "-h", "--host", "-p", "--prompt", "-C", "-T", "-U",
            "-r", "-t", "-D", "--chdir", "-R", "--chroot",
        ],
        shell: &["-s", "--shell", "-i", "--login"],
        own_words: 0,
    },
    Wrapper {
        name: "doas",
        valued: &["-u", "-C"],
        shell: &["-s"],
        own_words: 0,
    },
];

/// ssh's options whose value is the next word.
const SSH_VALUED: &str = "BbcDEeFIiJLlmOopQRSWw";

/// Whether what `command` starts runs the lines it reads.
pub(super) fn runs_its_input(command: &str) -> bool {
    if command.trim().is_empty() {
        return true; // The user's own shell.
    }
    simple_commands(command).is_some_and(|all| all.iter().any(|words| runs(words)))
}

/// Whether `command` leaves its tab to a shell that runs here, so that a line
/// typed first is that shell's to read: not at the far end of `ssh`, nor behind
/// `sudo`, which may ask for a password.
pub(super) fn runs_a_shell_here(command: &str) -> bool {
    command.trim().is_empty() || names_a_shell_here(command)
}

/// Whether each shell that `command` has read its tab asks for paste marks at
/// each prompt. bash isn't known to: macOS's own never does. Nor is one that
/// `command` doesn't name, a zsh or fish given a command, which may be a bash,
/// or one with an option off (`zsh +Z` has no line editor).
pub(super) fn asks_at_each_prompt(command: &str) -> bool {
    let asks = |words: &Vec<String>| {
        let words = past_its_own(words);
        let known = (words.first()).is_some_and(|w| matches!(program(w), "zsh" | "fish"));
        let odd = |w: &String| {
            let short = w.starts_with('-') && !w.starts_with("--") && w.contains('c');
            short || w.starts_with('+') || w.starts_with("--command")
        };
        known && !words.iter().any(odd)
    };
    names_a_shell_here(command)
        && simple_commands(command)
            .is_some_and(|all| all.iter().filter(|words| runs(words)).all(asks))
}

/// Whether a bash started with `args` reads its commands from the terminal: it
/// was given no script, nor a command, whatever that runs.
#[cfg(any(target_os = "macos", test))]
pub(super) fn bash_reads_the_terminal(args: &[String]) -> bool {
    let command = |w: &String| w.starts_with('-') && !w.starts_with("--") && w.contains('c');
    !args.iter().any(command) && shell_runs("bash", args)
}

/// Whether `command` names the shell it leaves its tab to.
fn names_a_shell_here(command: &str) -> bool {
    let last = simple_commands(command).and_then(|all| all.into_iter().rfind(|w| !w.is_empty()));
    last.is_some_and(|words| {
        let words = past_its_own(&words);
        (words.first()).is_some_and(|first| SHELLS.contains(&program(first))) && runs(words)
    })
}

/// `words` from its program on, past the assignments and `exec` before it.
fn past_its_own(words: &[String]) -> &[String] {
    let own = |w: &&String| is_assignment(w) || w.as_str() == "exec";
    &words[words.iter().take_while(own).count()..]
}

/// The simple commands of `line` that read the terminal, each as its words
/// with their quotes gone: all but those a pipe feeds. A redirection of a
/// command's input is its word `<`. `None` for a line spyc can't read.
fn simple_commands(line: &str) -> Option<Vec<Vec<String>>> {
    let (mut all, mut words, mut piped) = (Vec::new(), Vec::new(), false);
    let mut word: Option<String> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => word.push(chars.next()?),
                        c => word.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_default().push(chars.next()?),
            ' ' | '\t' => words.extend(word.take()),
            '<' => {
                words.extend(word.take());
                words.push("<".to_string());
            }
            // `2>&1` and `&>` go on with the command.
            '&' if word.as_ref().is_some_and(|w| w.ends_with('>')) => {
                word.get_or_insert_default().push(c);
            }
            ';' | '\n' | '|' | '&' => {
                words.extend(word.take());
                let ended = std::mem::take(&mut words);
                if !piped {
                    all.push(ended);
                }
                piped = c == '|' && chars.peek() != Some(&'|');
                chars.next_if_eq(&c);
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    if !piped {
        all.push(words);
    }
    Some(all)
}

/// The file name of `word`, a program's: `$SHELL` is the user's own shell.
fn program(word: &str) -> &str {
    match word {
        "$SHELL" | "${SHELL}" => "sh",
        _ => word.rsplit('/').next().unwrap_or(word),
    }
}

/// Whether the simple command `words` runs the lines it reads.
fn runs(words: &[String]) -> bool {
    let words = &words[words.iter().take_while(|w| is_assignment(w)).count()..];
    let Some((first, rest)) = words.split_first() else {
        return false;
    };
    let name = program(first);
    if rest.iter().any(|w| w == "<") {
        return false; // It reads a file.
    }
    if SHELLS.contains(&name) {
        return shell_runs(name, rest);
    }
    if let Some(wrapper) = WRAPPERS.iter().find(|w| w.name == name) {
        return wrapped_runs(wrapper, rest);
    }
    match name {
        "su" => su_runs(rest),
        "autossh" => ssh_runs(name, rest),
        _ if crate::remote::ssh::is_ssh(name) => ssh_runs(name, rest),
        "mosh" | "et" => mosh_runs(rest),
        "docker" | "podman" | "nerdctl" | "kubectl" | "oc" => container_runs(rest),
        "login" | "tmux" | "screen" | "zellij" => true,
        _ => agent_runs(words),
    }
}

/// `rest`, a wrapper's words after its name: the command among them.
fn wrapped_runs(wrapper: &Wrapper, rest: &[String]) -> bool {
    let (mut at, mut shell) = (0, false);
    while let Some(word) = rest.get(at).filter(|w| w.starts_with('-')) {
        at += 1;
        if word == "--" {
            break;
        }
        let (starts, valued) = wrapper.option(word);
        shell |= starts;
        at += usize::from(valued);
    }
    let command = rest.get(at + wrapper.own_words..).unwrap_or_default();
    let command = &command[command.iter().take_while(|w| is_assignment(w)).count()..];
    if command.is_empty() {
        shell
    } else {
        runs(command)
    }
}

/// `rest`, the words after the shell `name`: whether it reads the terminal,
/// given no script or command of its own.
fn shell_runs(name: &str, rest: &[String]) -> bool {
    if name == "pwsh" {
        let has = |options: &[&str]| {
            (rest.iter()).any(|w| options.iter().any(|option| w.eq_ignore_ascii_case(option)))
        };
        let given = ["-c", "-Command", "-f", "-File", "-e", "-EncodedCommand"];
        return has(&["-NoExit"]) || !has(&given);
    }
    let valued: &[&str] = match name {
        "nu" => &["--config", "--env-config", "-e", "--execute", "--log-level"],
        "xonsh" => &["--rc", "-D", "--shell-type"],
        "fish" => &["-C", "--init-command", "-d", "--debug", "-o", "-p", "-f"],
        _ => &["--rcfile", "--init-file", "--emulate", "-O", "+O"],
    };
    let mut words = rest.iter();
    let mut given = false;
    while let Some(word) = words.next() {
        let word = word.as_str();
        if !word.starts_with(['-', '+']) || word == "-" {
            // The command itself, or a script; a lone `-` ends the options.
            return if given {
                runs_its_input(word)
            } else {
                word == "-"
            };
        }
        if valued.contains(&word) {
            words.next();
            continue;
        }
        if word.starts_with("--") {
            given |= matches!(word, "--command" | "--commands");
            continue;
        }
        if matches!(name, "nu" | "xonsh" | "fish") {
            given |= word == "-c";
            continue;
        }
        // `-s` reads the terminal, whatever words follow.
        if word.starts_with('-') && word.contains('s') {
            return true;
        }
        given |= word.starts_with('-') && word.contains('c');
        if word.ends_with('o') {
            words.next();
        }
    }
    !given
}

/// `rest`, su's words: its user's shell, unless it is given a command.
fn su_runs(rest: &[String]) -> bool {
    let given = rest
        .iter()
        .position(|w| matches!(w.as_str(), "-c" | "--command"));
    given.is_none_or(|at| rest.get(at + 1).is_some_and(|c| runs_its_input(c)))
}

/// `rest`, ssh's words: the user's shell on the host, unless it is given a
/// command there or told to run none.
fn ssh_runs(name: &str, rest: &[String]) -> bool {
    let mut words = rest.iter();
    let mut host = false;
    while let Some(word) = words.next() {
        let Some(options) = word.strip_prefix('-') else {
            if !host {
                host = true;
                continue;
            }
            let command: Vec<&str> = std::iter::once(word)
                .chain(words)
                .map(String::as_str)
                .collect();
            return runs_its_input(&command.join(" "));
        };
        for (at, option) in options.char_indices() {
            if matches!(option, 'N' | 'W' | 'Q' | 'V' | 'G' | 'O') {
                return false;
            }
            if SSH_VALUED.contains(option) || (name == "autossh" && option == 'M') {
                // The value is the rest of the word, or the next.
                if at + 1 == options.len() {
                    words.next();
                }
                break;
            }
        }
    }
    host
}

/// `rest`, mosh's or et's words: the user's shell on the host, unless a
/// command follows it.
fn mosh_runs(rest: &[String]) -> bool {
    let options = rest.iter().take_while(|w| w.starts_with('-')).count();
    let command = rest.get(options + 1..).unwrap_or_default();
    let command = match command.split_first() {
        Some((dashes, command)) if dashes == "--" => command,
        _ => command,
    };
    command.is_empty() || runs(command)
}

/// `rest`, the words of a program that runs containers: whether the command
/// it runs in one is a shell. The first shell named after `exec` or `run` is
/// taken for that command, since which options take a value is a long list.
fn container_runs(rest: &[String]) -> bool {
    let Some(at) = rest.iter().position(|w| w == "exec" || w == "run") else {
        return false;
    };
    let command = &rest[at + 1..];
    let shell = (command.iter()).position(|w| SHELLS.contains(&program(w)));
    shell.is_some_and(|at| runs(&command[at..]))
}

/// Whether `words` start an agent that takes prompts at the terminal, rather
/// than one given its prompt to answer once.
fn agent_runs(words: &[String]) -> bool {
    use crate::state::sessions::AgentKind;
    let once = |options: &[&str]| words[1..].iter().any(|w| options.contains(&w.as_str()));
    match crate::agent::detect(&words[0]).kind() {
        AgentKind::Other => false,
        AgentKind::Codex => !once(&["exec", "e", "review"]),
        _ => !once(&["-p", "--print", "--prompt"]),
    }
}

#[cfg(test)]
mod tests {
    use super::{asks_at_each_prompt, bash_reads_the_terminal, runs_a_shell_here, runs_its_input};

    #[test]
    fn a_line_typed_first_is_read_by_a_shell_that_runs_here() {
        for (command, here) in [
            ("", true),
            ("zsh", true),
            ("FOO=1 exec /bin/bash -l", true),
            ("cd /tmp && zsh", true),
            ("ssh far", false),
            ("sudo -i", false),
            ("claude", false),
            ("zsh -c cat", false),
            ("zsh; ssh far", false),
        ] {
            assert_eq!(runs_a_shell_here(command), here, "{command:?}");
        }
    }

    #[test]
    fn a_shell_asks_at_each_prompt_only_if_it_is_known_to() {
        for (command, asks) in [
            ("zsh", true),
            ("cd /tmp && exec /opt/homebrew/bin/fish", true),
            ("/bin/bash --norc", false),
            ("", false),
            ("$SHELL", false),
            ("zsh -c cat", false),
            ("ssh far", false),
            ("zsh -c 'exec /bin/bash --norc'", false),
            ("zsh -ic 'x; exec bash'", false),
            ("fish -c bash", false),
            ("/bin/bash --norc; zsh", false),
            ("sudo -i; zsh", false),
            ("zsh +Z", false),
            ("zsh -o vi; fish -C 'set x 1'", true),
        ] {
            assert_eq!(asks_at_each_prompt(command), asks, "{command:?}");
        }
    }

    /// Unlike a tab's command, one given `-c 'exec zsh'` is no bash at a prompt.
    #[test]
    fn a_bash_reads_the_terminal_unless_it_is_given_what_to_run() {
        for (args, reads) in [
            ("", true),
            ("-l", true),
            ("--norc -i", true),
            ("--rcfile notes -o noclobber", true),
            ("-s one", true),
            ("run.sh", false),
            ("-x run.sh", false),
            ("--norc run.sh -i", false),
            ("-c zsh", false),
            ("-ic claude", false),
        ] {
            let args = Vec::from_iter(args.split_whitespace().map(str::to_owned));
            assert_eq!(bash_reads_the_terminal(&args), reads, "{args:?}");
        }
    }

    #[test]
    fn a_shell_runs_what_it_reads_unless_it_is_given_a_command() {
        for command in [
            "",
            "zsh",
            "/bin/sh",
            "bash -l",
            "FOO=1 zsh -i",
            "bash --rcfile notes -o noclobber",
            "ssh host",
            "claude",
        ] {
            assert!(runs_its_input(command), "{command:?}");
        }
        for command in [
            "cat",
            "sh -c 'exec cat'",
            "FOO=1 bash -lc cat",
            "sh run.sh",
            "vim notes.txt",
        ] {
            assert!(!runs_its_input(command), "{command:?}");
        }
    }

    /// The shell is found behind the words in front, in quotes, and where a
    /// program runs it for the user elsewhere.
    #[test]
    fn a_shell_is_found_behind_the_words_in_front() {
        let runs = "exec zsh|exec -a name zsh|exec $SHELL|env zsh|env -u A B=1 zsh|nice zsh|\
                    nice -n 5 zsh|arch -arm64 zsh|arch -arch arm64 zsh|time caffeinate -i zsh|\
                    sudo -s|sudo -i|sudo -u me -i|sudo -iu me|sudo -Eiu me|sudo -ume -s|sudo su -|sudo zsh|doas zsh|doas -s|\
                    cd /tmp && zsh|cd '/a && b'; exec zsh|FOO='a b' zsh|'/bin/zsh'|\
                    \"/opt/my shells/zsh\" -l|bash -s one|bash -eo pipefail|bash --rcfile=x|\
                    zsh -o vi|zsh --emulate sh|fish -C 'set x 1'|fish --init-command 'set x 1'|\
                    bash -ic 'x; exec bash'|rbash|nu|pwsh -NoLogo|xonsh|tmux|\
                    docker exec -it box bash|podman run -it --rm box sh|\
                    docker compose exec web sh|kubectl exec -it pod -- bash|\
                    ssh -p 22 -t host|/usr/bin/ssh host|ssh host zsh|autossh -M 0 host|\
                    mosh host|et host|su - me|su me -c zsh|exec claude|env A=1 codex";
        let doesnt = "ssh host 'cat > file'|ssh host vim x|ssh -N host|ssh -L 1:h:2 -N host|\
                      su me -c vim|sudo vim x|sudo -u me cat|sudo -nu me cat|sudo -uis cat|zsh run.zsh|bash -x run.sh|\
                      bash < run.sh|env|env FOO=1|env vim|exec cat|cd /tmp && vim x|\
                      echo zsh|vim zsh|claude -p hello|claude --print hi|codex exec hi|\
                      codex -m o3 exec hi|docker exec box ls|docker exec -it box vim x|\
                      pwsh -Command ls|nu -c ls|mosh host -- vim";
        let mut wrong = Vec::new();
        for (wanted, commands) in [(true, runs), (false, doesnt)] {
            let commands = commands.split('|').map(str::trim);
            wrong.extend(commands.filter(|c| runs_its_input(c) != wanted));
        }
        // What a pipe feeds reads that, not the pane.
        let piped = ["cat notes | sh", "FOO=1 cat notes | zsh"];
        wrong.extend(piped.into_iter().filter(|c| runs_its_input(c)));
        assert_eq!(wrong, Vec::<&str>::new(), "each read the other way");
    }

    /// What spyc can't read, or doesn't know, gets its paste at once.
    #[test]
    fn what_isnt_known_is_taken_for_no_shell() {
        for command in ["my-wrapper zsh", "zsh 'open", "python3", "zsh \\"] {
            assert!(!runs_its_input(command), "{command:?}");
        }
    }
}
