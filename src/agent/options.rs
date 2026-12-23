//! What spyc knows of the command lines of claude, agy and zot: the options
//! each takes and what follows them, the flags by which each resumes a
//! conversation, and its commands. [`super::resume`] reads a line by them.
//!
//! An option missing here isn't known to take a value or none, so a word after
//! it, or text with a blank joined to it, may be a prompt, and a restore holds
//! its tab ([`super::resume::Gives::Unknown`]): a held tab costs a `^a R`, a
//! prompt sent twice can't be taken back. The tab says that spyc can't tell.
//! `options_tests.rs` holds the lists against the agents' own help.

use super::codex_command::option_parts;

/// What an option takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Takes {
    /// The next word, whatever it looks like, or the one joined to it.
    Value,
    /// The next word unless it starts with `-` (`--debug api`), or the one
    /// joined to it. The agent reads such a word as the value, so it is no
    /// prompt.
    Optional,
    /// Every word up to the next that starts with `-` (`--add-dir a b`), or
    /// the one joined to it.
    Values,
    /// The agent's prompt, as [`Self::Value`] (`agy -i "fix it"`).
    Prompt,
    /// Whatever follows, the command does a job a second start would do again:
    /// the agent answers one prompt and exits (`-p`), or it starts a session
    /// elsewhere (`--cloud`, `--bg`).
    OneShot,
    /// Nothing: the word after it is its own.
    Nothing,
}

/// How an agent's command line is read.
#[derive(Clone, Copy)]
pub(super) struct Agent {
    /// The program's name, by which a later command of the line is told, and
    /// what an empty line starts.
    pub(super) program: &'static str,
    /// Whether a word names a conversation, and whether the next is its id.
    pub(super) selector: fn(&str) -> Option<Id>,
    /// Its other options, by what they take.
    pub(super) options: &'static [(Takes, &'static [&'static str])],
    /// Its short options typed as one word with a resume among them.
    pub(super) bundle: fn(&str) -> Bundle,
    /// The first words that name a command of its own, whose options they
    /// take and which gives the agent no prompt.
    pub(super) commands: &'static [&'static str],
    /// Those of a job a second start would do again, or that may have a
    /// prompt among their words.
    pub(super) jobs: &'static [&'static str],
    /// The commands and options that go to a session of its own that runs
    /// already, or end one.
    pub(super) sessions: &'static [&'static str],
    /// Whether its long options may have one dash.
    pub(super) one_dash: bool,
}

impl Agent {
    /// `word` with the two dashes of the long option it is, if it has one.
    pub(super) fn long(&self, word: String) -> String {
        if !self.one_dash || !word.starts_with('-') || word.starts_with("--") {
            return word;
        }
        let long = format!("-{word}");
        let known = self.reads(&long).1.is_some() || (self.selector)(&long).is_some();
        if known { long } else { word }
    }

    /// The name of the option `word`, what it takes when it is known, and
    /// whether that is joined to it.
    pub(super) fn reads<'w>(&self, word: &'w str) -> (&'w str, Option<Takes>, bool) {
        let takes = |name: &str| {
            let mut all = self.options.iter();
            all.find(|(_, names)| names.contains(&name))
                .map(|(takes, _)| *takes)
        };
        // One dash may begin a longer name: zot's `-nc` is no `-n`.
        if let Some(whole) = takes(word) {
            return (word, Some(whole), false);
        }
        let (name, joined) = option_parts(word);
        (name, takes(name), joined)
    }
}

/// A word of short options, as [`Agent::bundle`] reads it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bundle {
    /// No resume with another option.
    No,
    /// A resume with `-p` alone, and whether the next word is its id.
    Print(Id),
    /// A resume with an option that may take the rest of the word.
    Unclear,
}

/// Whether the word after a resume flag is its conversation's id.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Id {
    /// Never: it is joined to the flag, or the flag takes none.
    Joined,
    /// When it isn't an option.
    Optional,
    /// Always.
    Required,
}

/// Claude 2.1.355's `--help`, and for what that leaves out its CLI reference
/// (code.claude.com/docs/en/cli-reference, 2026-12-23).
pub(super) static CLAUDE: Agent = Agent {
    program: "claude",
    selector: claude_selector,
    options: &[
        (
            Takes::Value,
            &[
                "--agent",
                "--agents",
                "--append-system-prompt",
                "--autocompact",
                "--debug-file",
                "--effort",
                "--fallback-model",
                "--input-format",
                "--json-schema",
                "--max-budget-usd",
                "--model",
                "-n",
                "--name",
                "--output-format",
                "--permission-mode",
                "--permission-prompts",
                "--plugin-dir",
                "--plugin-url",
                "--remote-control-session-name-prefix",
                "--setting-sources",
                "--settings",
                "--system-prompt",
                "--system-prompt-snapshot",
                "--advisor",
                "--append-subagent-system-prompt",
                "--append-subagent-system-prompt-file",
                "--append-system-prompt-file",
                "--correlation-id",
                "--max-turns",
                "--metadata",
                "--permission-prompt-tool",
                "--ref",
                "--system-prompt-file",
                "--teammate-mode",
            ],
        ),
        (
            Takes::Values,
            &[
                "--add-dir",
                "--allowedTools",
                "--allowed-tools",
                "--betas",
                "--disallowedTools",
                "--disallowed-tools",
                "--file",
                "--mcp-config",
                "--tools",
                "--channels",
                "--dangerously-load-development-channels",
            ],
        ),
        (
            Takes::Optional,
            &[
                "-d",
                "--debug",
                "--prompt-suggestions",
                "--remote-control",
                "--rc",
                "-w",
                "--worktree",
            ],
        ),
        (
            Takes::Nothing,
            &[
                "--allow-account-switch",
                "--allow-dangerously-skip-permissions",
                "--ax-screen-reader",
                "--bare",
                "--brief",
                "--chrome",
                "--dangerously-skip-permissions",
                "--desktop",
                "--disable-slash-commands",
                "--exclude-dynamic-system-prompt-sections",
                "--forward-subagent-text",
                "-h",
                "--help",
                "--ide",
                "--include-hook-events",
                "--include-partial-messages",
                "--no-chrome",
                "--no-session-persistence",
                "--replay-user-messages",
                "--restricted",
                "--safe-mode",
                "--strict-mcp-config",
                "--tmux",
                "--verbose",
                "-v",
                "--version",
                "--enable-auto-mode",
                "--init",
                "--init-only",
                "--maintenance",
                "--mcp-debug",
            ],
        ),
        (
            Takes::OneShot,
            &[
                "-p",
                "--print",
                "--bg",
                "--background",
                "--cloud",
                "--remote",
                "--environment",
                "--exec",
            ],
        ),
    ],
    bundle: claude_bundle,
    commands: &[
        "accept-program",
        "agents",
        "attach",
        "auth",
        "auto-mode",
        "config",
        "daemon",
        "doctor",
        "gateway",
        "install",
        "kill",
        "logs",
        "mcp",
        "migrate-installer",
        "plugin",
        "plugins",
        "project",
        "purge",
        "remote-control",
        "respawn",
        "rm",
        "self-hosted-agent-proxy",
        "self-hosted-runner",
        "setup-token",
        "stop",
        "update",
        "upgrade",
    ],
    jobs: &["import", "ultrareview"],
    sessions: &["attach", "kill", "respawn", "rm", "stop"],
    one_dash: false,
};

/// Agy 1.5.25's `--help`, read by what it says of each option, as it names no
/// values; `-m` is an older agy's.
pub(super) static AGY: Agent = Agent {
    program: "agy",
    selector: |word| match option_parts(word) {
        ("--conversation" | "--resume" | "-r", false) => Some(Id::Required),
        ("--conversation" | "--resume" | "--continue", _) | ("-c", false) => Some(Id::Joined),
        ("-c" | "-r", true) if word[2..].starts_with('=') => Some(Id::Joined),
        _ => None,
    },
    options: &[
        (
            Takes::Value,
            &[
                "--add-dir",
                "--agent",
                "--effort",
                "--input-format",
                "--json-schema",
                "--log-file",
                "--mode",
                "-m",
                "--model",
                "--output-format",
                "--print-timeout",
                "--project",
                "--settings",
            ],
        ),
        (Takes::Prompt, &["-i", "--prompt-interactive"]),
        (
            Takes::Nothing,
            &[
                "--dangerously-skip-permissions",
                "--disable-slash-commands",
                "-h",
                "--help",
                "--new-project",
                "--remote-agent",
                "--remote-control",
                "--sandbox",
                "--version",
            ],
        ),
        (Takes::OneShot, &["-p", "--print", "--prompt"]),
    ],
    bundle: |_| Bundle::No,
    commands: &[
        "acp",
        "agent",
        "agents",
        "changelog",
        "conversations",
        "help",
        "install",
        "mcp",
        "mic-serve",
        "models",
        "plugin",
        "plugins",
        "remote-control",
        "update",
        "usage",
    ],
    jobs: &[],
    sessions: &[],
    // Not in its help, which writes two.
    one_dash: true,
};

/// Zot 0.2.3's `--help`, and its README and docs/continuous.md
/// (github.com/patriceckhart/zot, 2026-12-23).
pub(super) static ZOT: Agent = Agent {
    program: "zot",
    selector: |word| match option_parts(word) {
        ("--session", false) => Some(Id::Required),
        ("--session" | "--continue" | "--resume", _) | ("-c" | "-r", false) => Some(Id::Joined),
        ("-c" | "-r", true) if word[2..].starts_with('=') => Some(Id::Joined),
        _ => None,
    },
    options: &[
        (
            Takes::Value,
            &[
                "--provider",
                "--model",
                "--api-key",
                "--base-url",
                "--reasoning",
                "--system-prompt",
                "--append-system-prompt",
                "--append-compaction-prompt",
                "-s",
                "--session-name",
                "--cwd",
                "--tools",
                "-e",
                "--ext",
                "--max-steps",
                "--stats",
                "--continuous",
                "--continuous-workspace",
                "--continuous-conversation",
                "--continuous-token",
                "--continuous-token-file",
                "--continuous-tls-ca",
            ],
        ),
        (
            Takes::Nothing,
            &[
                "--insecure",
                "--show-reasoning",
                "--no-session",
                "--no-tools",
                "--no-yolo",
                "--no-ext",
                "--no-mcp",
                "--no-skill",
                "-nc",
                "--no-context-files",
                "--codemode",
                "--codemode-only",
                "--list-models",
                "--list-models-json",
                "-h",
                "--help",
                "-v",
                "--version",
            ],
        ),
        (Takes::OneShot, &["-p", "--print", "--json", "--stream"]),
    ],
    bundle: |_| Bundle::No,
    commands: &[
        "auth",
        "ext",
        "rpc",
        "sessions",
        "telegram-bot",
        "tg",
        "update",
    ],
    jobs: &["continuous", "run"],
    sessions: &[
        "--continuous",
        "--continuous-workspace",
        "--continuous-conversation",
    ],
    one_dash: false,
};

/// Zot as a fresh start reads it: `-s NAME` "creates or resumes" the session
/// of that name, so it would go on in one that is there. A save and a restore
/// of its own tab keep it, by [`ZOT`].
pub(super) static FRESH_ZOT: Agent = Agent {
    selector: |word| match option_parts(word) {
        ("-s" | "--session-name", false) => Some(Id::Required),
        ("-s" | "--session-name", true) => Some(Id::Joined),
        _ => (ZOT.selector)(word),
    },
    ..ZOT
};

/// Whether `word` is one of claude's resume flags: `--resume`/`-r`, `--from-pr`
/// and `--teleport` take an optional id, `--session-id` needs one,
/// `--continue`/`-c` takes none, and nor does `--fork-session`, which turns a
/// resume into a branch (a saved fork resumes its own conversation). A value
/// can be joined on instead, `--resume=ID` or `-rID`, and `-c` run into `-r`.
fn claude_selector(word: &str) -> Option<Id> {
    if word.starts_with("--") {
        return match option_parts(word) {
            ("--resume" | "--from-pr" | "--teleport", false) => Some(Id::Optional),
            ("--session-id", false) => Some(Id::Required),
            (
                "--resume" | "--from-pr" | "--teleport" | "--session-id" | "--continue"
                | "--fork-session",
                _,
            ) => Some(Id::Joined),
            _ => None,
        };
    }
    let short = word.strip_prefix('-')?;
    let after_c = short.trim_start_matches('c');
    if let Some(id) = after_c.strip_prefix('r') {
        return Some(if id.is_empty() {
            Id::Optional
        } else {
            Id::Joined
        });
    }
    let is_c = after_c.len() < short.len() && (after_c.is_empty() || after_c.starts_with('='));
    is_c.then_some(Id::Joined)
}

/// Whether `word` is claude's `-c` or `-r` typed as one word with another
/// short option: `-cp` is `-c -p`, and `-cd api` gives `-d` a value.
fn claude_bundle(word: &str) -> Bundle {
    let Some(short) = word.strip_prefix('-') else {
        return Bundle::No;
    };
    let rest = short.trim_start_matches(['c', 'p']);
    let flags = &short[..short.len() - rest.len()];
    let resumes = flags.contains('c') || rest.starts_with('r');
    match rest.chars().next() {
        None | Some('r') if resumes && flags.contains('p') => Bundle::Print(match rest {
            "r" => Id::Optional,
            _ => Id::Joined,
        }),
        Some('d' | 'n' | 'w') if resumes => Bundle::Unclear,
        _ => Bundle::No,
    }
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
