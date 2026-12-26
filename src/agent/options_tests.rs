//! What spyc makes of an agent's command line, held against what the agent's
//! own help says its options take, a row an option.

use super::{AGY, Agent, CLAUDE, Takes, ZOT};
use crate::agent::resume::{
    self, fresh_start_gives_a_prompt, reconstruct_saved_tab, sends_its_prompt_again,
};
use crate::state::sessions::SavedTab;

/// The options of claude 2.1.355, as its `--help` writes them, then those only
/// its CLI reference has (code.claude.com/docs/en/cli-reference, 2026-12-23).
/// `once` is this file's word for one that does a job, whatever it takes.
const CLAUDE_HELP: &str = "\
--add-dir <directories...>
--agent <agent>
--agents <json-or-file>
--allow-account-switch
--allow-dangerously-skip-permissions
--allowedTools, --allowed-tools <tools...>
--append-system-prompt <prompt>
--autocompact <auto|tokens>
--ax-screen-reader
--bg, --background once
--bare
--betas <betas...>
--brief
--chrome
--cloud once
-c, --continue
--dangerously-skip-permissions
-d, --debug [filter]
--debug-file <path>
--desktop
--disable-slash-commands
--disallowedTools, --disallowed-tools <tools...>
--effort <level>
--environment once
--exclude-dynamic-system-prompt-sections
--fallback-model <model>
--file <specs...>
--fork-session
--forward-subagent-text
--from-pr [value]
-h, --help
--ide
--include-hook-events
--include-partial-messages
--input-format <format>
--json-schema <schema>
--max-budget-usd <amount>
--mcp-config <configs...>
--model <model>
-n, --name <name>
--no-chrome
--no-session-persistence
--output-format <format>
--permission-mode <mode>
--permission-prompts <target>
--plugin-dir <path>
--plugin-url <url>
-p, --print once
--prompt-suggestions [value]
--remote-control [name]
--remote-control-session-name-prefix <prefix>
--replay-user-messages
--restricted
-r, --resume [value]
--safe-mode
--session-id <uuid>
--setting-sources <sources>
--settings <file-or-json>
--strict-mcp-config
--system-prompt <prompt>
--system-prompt-snapshot <on|off>
--teleport [session]
--tmux
--tools <tools...>
--verbose
-v, --version
-w, --worktree [name]
--advisor <model>
--append-subagent-system-prompt <text>
--append-subagent-system-prompt-file <path>
--append-system-prompt-file <path>
--channels <servers...>
--correlation-id <id>
--dangerously-load-development-channels <servers...>
--enable-auto-mode
--exec once
--init
--init-only
--maintenance
--max-turns <n>
--mcp-debug
--metadata <key=value>
--permission-prompt-tool <tool>
--rc [name]
--ref <branch>
--remote once
--system-prompt-file <path>
--teammate-mode <mode>
";

/// The options of agy 1.5.25, from its `--help`, which names no values: they
/// are read from what it says of each. `prompt` takes the agent's prompt.
/// `-m` is no longer in it.
const AGY_HELP: &str = "\
--add-dir <directory>
--agent <agent>
-c, --continue
-r, --resume, --conversation <id>
--dangerously-skip-permissions
--disable-slash-commands
--effort <level>
-h, --help
-i, --prompt-interactive prompt
--input-format <format>
--json-schema <schema>
--log-file <path>
--mode <mode>
-m, --model <model>
--new-project
--output-format <format>
-p, --print, --prompt once
--print-timeout <duration>
--project <project>
--remote-agent
--remote-control
--sandbox
--settings <file-or-json>
--version
";

/// The options of zot 0.2.3, from its `--help`, and those of its README and
/// docs/continuous.md (github.com/patriceckhart/zot, 2026-12-23).
const ZOT_HELP: &str = "\
-p, --print, --json, --stream once
--provider <id>
--model <id>
--api-key <key>
--base-url <url>
--insecure
--reasoning <level>
--show-reasoning
--system-prompt <text>
--append-system-prompt <text>
--append-compaction-prompt <text>
-c, --continue
-r, --resume
--session <path>
-s, --session-name <name>
--no-session
--cwd <path>
--no-tools
--tools <csv>
--no-yolo
-e, --ext <path>
--no-ext
--no-mcp
--no-skill
-nc, --no-context-files
--codemode, --codemode-only
--max-steps <n>
--stats <path>
--continuous <address>
--continuous-workspace <name>
--continuous-conversation <id>
--continuous-token <token>
--continuous-token-file <path>
--continuous-tls-ca <path>
--list-models, --list-models-json
-h, --help
-v, --version
";

/// The commands of claude 2.1.355's `--help`, then those only its CLI
/// reference has.
const CLAUDE_COMMANDS: &str = "\
accept-program agents attach auth auto-mode doctor gateway import install logs
mcp plugin plugins purge respawn rm setup-token stop kill ultrareview update
upgrade
config daemon migrate-installer project remote-control self-hosted-agent-proxy
self-hosted-runner";

/// The commands of agy 1.5.25's `--help`.
const AGY_COMMANDS: &str = "\
acp agent agents changelog conversations help install mcp mic-serve models
plugin plugins remote-control update usage";

/// The commands of zot 0.2.3's `--help`, then those only its README and
/// docs/continuous.md have.
const ZOT_COMMANDS: &str = "\
ext rpc telegram-bot tg update
auth continuous run sessions";

/// Every option of `help` with what follows it there.
fn options(help: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    help.lines().flat_map(|line| {
        let form = line
            .split_whitespace()
            .find(|w| !w.starts_with('-'))
            .unwrap_or("");
        line.split_whitespace()
            .filter(|w| w.starts_with('-'))
            .map(move |name| (name.trim_end_matches(','), form))
    })
}

/// A tab running `command`, of the agent it names, no conversation of it known,
/// or one by a name, which claude finds for itself.
fn tab(command: &str, known: bool) -> SavedTab {
    let mut agents = ["claude", "agy", "zot"].into_iter();
    let agent = agents.find(|agent| command.contains(agent)).unwrap();
    serde_json::from_value(serde_json::json!({
        "command": command, "label": agent, "cwd": "/tmp", "agent_kind": agent,
        "agent_session_id": known.then_some("a-name"),
    }))
    .unwrap()
}

/// Whether a restore holds `command`'s tab for a prompt.
fn held(command: &str) -> bool {
    fresh_start_gives_a_prompt(&tab(command, false))
}

/// The lines `option` is tried in, and whether each gives `agent` a prompt or a
/// job.
fn lines_of(agent: &str, option: &str, form: &str) -> Vec<(String, bool)> {
    let long = option.starts_with("--");
    let mut lines = match form {
        "once" => vec![("", true), ("=\"fix it\"", true)],
        "prompt" => vec![(" \"fix it\"", true), ("=\"fix it\"", true), (" -x", true)],
        "" => vec![("", false), (" fix", true), (" \"fix it\"", true)],
        _ if form.ends_with("...>") => vec![
            (" a", false),
            (" a b", false),
            (" a -- \"fix it\"", true),
            (" a --verbose \"fix it\"", true),
        ],
        _ if form.starts_with('[') => vec![
            ("", false),
            (" a", false),
            (" \"two words\"", false),
            (" a \"fix it\"", true),
        ],
        _ => vec![
            (" a", false),
            (" \"two words\"", false),
            (" a \"fix it\"", true),
        ],
    };
    if long && form.contains(['<', '[']) {
        lines.extend([("=a", false), ("=\"two words\"", false), ("=a fix", true)]);
    }
    let all = lines.into_iter();
    all.map(|(rest, gives)| (format!("{agent} {option}{rest}"), gives))
        .collect()
}

/// Each option, alone and with its value, holds no tab, and a prompt after it
/// or in it does (#2478).
#[test]
fn every_option_is_read_as_its_agent_reads_it() {
    let mut wrong = Vec::new();
    for (agent, help) in [
        ("claude", CLAUDE_HELP),
        ("agy", AGY_HELP),
        ("zot", ZOT_HELP),
    ] {
        for (option, form) in options(help) {
            for (line, gives) in lines_of(agent, option, form) {
                if held(&line) != gives {
                    wrong.push(format!("{line}: held is {}", !gives));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} lines: {wrong:#?}", wrong.len());
}

/// The lists have every option of the help above, each with what it takes, and
/// no other.
#[test]
fn the_lists_and_the_help_name_the_same_options() {
    let mut wrong = Vec::new();
    for (agent, help) in [(&CLAUDE, CLAUDE_HELP), (&AGY, AGY_HELP), (&ZOT, ZOT_HELP)] {
        for (option, form) in options(help) {
            let wants = match form {
                "once" => Takes::OneShot,
                "prompt" => Takes::Prompt,
                "" => Takes::Nothing,
                _ if form.ends_with("...>") => Takes::Values,
                _ if form.starts_with('[') => Takes::Optional,
                _ => Takes::Value,
            };
            let resumes = (agent.selector)(option).is_some();
            let listed = listed(agent, option);
            if !(resumes && listed.is_empty() || !resumes && listed == [wants]) {
                wrong.push(format!("{} {option} {form}: {listed:?}", agent.program));
            }
        }
        for name in agent.options.iter().flat_map(|(_, names)| *names) {
            if !options(help).any(|(option, _)| option == *name) {
                wrong.push(format!("{} {name} isn't in its help", agent.program));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // `-nc` is one option, not `-n` with a value.
    assert_eq!(ZOT.reads("-nc"), ("-nc", Some(Takes::Nothing), false));
}

/// The lists have every command of the help above and no other.
#[test]
fn the_lists_and_the_help_name_the_same_commands() {
    for (agent, help) in [
        (&CLAUDE, CLAUDE_COMMANDS),
        (&AGY, AGY_COMMANDS),
        (&ZOT, ZOT_COMMANDS),
    ] {
        let mut listed = [agent.commands, agent.jobs].concat();
        let mut named: Vec<&str> = help.split_whitespace().collect();
        listed.sort_unstable();
        named.sort_unstable();
        assert_eq!(listed, named, "{}", agent.program);
    }
}

/// What a tab starts as beside the one that has its conversation: by no
/// option that would go on in that, whatever the option is called.
#[test]
fn a_fresh_start_names_no_conversation() {
    const ID: &str = "11111111-1111-1111-1111-111111111111";
    let mut wrong = Vec::new();
    for (line, fresh) in [
        ("zot -s chatty-lake", "zot"),
        ("zot -s chatty-lake --model x", "zot --model x"),
        ("zot --session-name chatty-lake", "zot"),
        ("zot --model x --session-name=chatty-lake", "zot --model x"),
        ("zot -s=chatty-lake", "zot"),
        ("zot --new-option -s chatty-lake", "zot --new-option"),
        ("zot --session a.jsonl", "zot"),
        ("zot -c", "zot"),
        ("zot -r", "zot"),
        // A value that looks like the option is one.
        ("zot --system-prompt -s", "zot --system-prompt -s"),
        ("agy --conversation ID", "agy"),
        ("agy --resume=ID --mode plan", "agy --mode plan"),
        ("agy -r ID", "agy"),
        ("agy -c", "agy"),
        ("claude --resume ID", "claude"),
        ("claude --session-id ID --ide", "claude --ide"),
        ("claude --from-pr 12", "claude"),
        ("claude --teleport ID", "claude"),
        ("claude -c --fork-session", "claude"),
    ] {
        let line = line.replace("ID", ID);
        let command = resume::fresh_command(&tab(&line, false));
        if command != fresh {
            wrong.push(format!("{line} => {command}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A save, and a restore of zot's own tab, keep the session its command names.
/// One that names none starts fresh, and says so if zot keeps a conversation.
#[test]
fn zots_own_tab_keeps_the_session_it_names_and_starts_fresh_without() {
    for (line, unknown) in [
        ("zot -s chatty-lake --model x", false),
        ("zot --session a.jsonl --model x", false),
        ("zot --session=a.jsonl", false),
        ("zot --continuous", false),
        ("zot --no-session", false),
        ("zot sessions", false),
        ("zot", true),
        ("zot --model x", true),
        ("zot --system-prompt -s", true),
    ] {
        assert_eq!(resume::command_without_zot_resume(line), line);
        let plan = reconstruct_saved_tab(&tab(line, false), std::path::Path::new("/tmp"), None);
        assert_eq!(plan.command, line);
        let said = matches!(plan.resume, crate::agent::ResumeAction::Unlearned);
        assert_eq!(said, unknown, "{line}");
    }
}

/// What `agent`'s list says `option` takes, once for each time it names it.
fn listed(agent: &Agent, option: &str) -> Vec<Takes> {
    let named = |names: &[&str]| names.iter().filter(|n| **n == option).count();
    let all = agent.options.iter();
    all.flat_map(|(takes, names)| std::iter::repeat_n(*takes, named(names)))
        .collect()
}

/// With its conversation known, claude goes back to it with each option as it
/// was and without the prompt after it.
#[test]
fn a_known_conversation_keeps_every_option_and_drops_the_prompt() {
    let mut wrong = Vec::new();
    for (option, form) in options(CLAUDE_HELP).filter(|(_, form)| *form != "once") {
        let value = if form.is_empty() { "" } else { " a" };
        let before = format!("claude --ide {option}{value}");
        let tab = tab(&format!("{before} -- \"fix it\""), true);
        let plan = reconstruct_saved_tab(&tab, std::path::Path::new("/tmp"), None);
        let resumes = resume::command_without_resume(&format!("claude {option} a"));
        let kept = if resumes.contains(option) {
            before.as_str()
        } else {
            "claude --ide"
        };
        if sends_its_prompt_again(&tab, &plan) || plan.command != kept {
            wrong.push(format!("{} => {}", tab.command, plan.command));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What starts at a restore: commands that give the agent no prompt, the
/// agent's own subcommands and what the shell adds among them.
#[test]
fn a_command_with_no_prompt_is_not_held() {
    let kept: Vec<&str> = [
        "claude",
        "claude agents",
        "claude remote-control",
        "claude mcp serve",
        "claude attach 7c5dcf5d",
        "claude daemon logs",
        "claude --verbose mcp list",
        "claude 2>err.log",
        "claude --model opus 2>&1 | tee log",
        "claude; exec zsh",
        "claude agents; claude mcp list",
        "claude; cat < notes",
        "claude --add-dir $(cat dirs)",
        "claude --append-system-prompt \"$(cat rules.md)\"",
        "claude --append-system-prompt=\"$(cat rules.md)\"",
        "claude --settings ~/a.json --model $MODEL",
        "claude .",
        "claude --",
        "claude --resume 'two words'",
        "claude --resume $(cat last)",
        "claude --new-option",
        "claude --new-option=api --verbose",
        "FOO=1 claude --advisor opus",
        "cd api && claude",
        "cd api && claude --model opus",
        "agy mcp list",
        "agy remote-control start",
        "agy -r 11111111-1111-1111-1111-111111111111",
        "zot rpc",
        "zot tg run",
        "zot --provider anthropic --reasoning high",
    ]
    .into_iter()
    .filter(|line| held(line))
    .collect();
    assert!(kept.is_empty(), "held for nothing: {kept:#?}");
}

/// What is held: a prompt however it is given, a job of the agent's, and
/// words that may be a prompt.
#[test]
fn a_command_that_may_give_a_prompt_is_held() {
    let sent: Vec<&str> = [
        "claude \"fix it\"",
        "claude fix",
        "claude -- agents",
        "claude < todo.md",
        "claude <<< hi",
        "cd api && claude \"fix it\"",
        "cat todo.md | claude",
        "cat todo.md | (claude)",
        "sh -c 'claude \"fix it\"'",
        "claude -",
        "claude; claude \"fix it\"",
        "claude $OPTIONS",
        "claude --append-system-prompt $(cat rules.md)",
        "claude --append-system-prompt=$(cat rules.md)",
        "claude --worktree `cat name`",
        "claude --new-option fix",
        "claude --new-option \"fix it\"",
        "claude --new-option=\"fix it\"",
        "claude --new-option -c fix",
        "claude --debug api \"fix it\"",
        "claude ultrareview 12",
        "claude import codex",
        "agy hi",
        "agy -m x --prompt-interactive=\"fix it\"",
        "zot hi",
        "zot run ./my-agent",
        "zot continuous run \"fix it\"",
    ]
    .into_iter()
    .filter(|line| !held(line))
    .collect();
    assert!(sent.is_empty(), "started again: {sent:#?}");
}

/// agy's prompt joined to its option goes with it where the conversation is
/// known, and isn't sent twice.
#[test]
fn agys_prompt_option_goes_with_its_prompt() {
    const ID: &str = "11111111-1111-1111-1111-111111111111";
    let home = tempfile::tempdir().unwrap();
    crate::state::sessions::with_agy_home(home.path(), || {
        let transcript = crate::state::sessions::agy_transcript_path(home.path(), ID);
        std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        std::fs::write(&transcript, "{}\n").unwrap();
        for given in [
            "--prompt-interactive=\"fix it\"",
            "--prompt-interactive \"fix it\"",
            "-i=\"fix it\"",
            "-i \"fix it\"",
            "-i -fix",
            "-i -c",
            "-prompt-interactive \"fix it\"",
        ] {
            let mut tab = tab(&format!("agy {given} --mode plan"), false);
            tab.agent_session_id = Some(ID.into());
            let plan = reconstruct_saved_tab(&tab, std::path::Path::new("/tmp"), None);
            assert!(!sends_its_prompt_again(&tab, &plan), "{given}: held");
            assert_eq!(
                plan.command,
                format!("agy --mode plan --conversation {ID}"),
                "{given}"
            );
        }
    });
}

/// A word after agy's `-i` is the prompt, one that looks like a resume too.
#[test]
fn agys_prompt_is_no_resume() {
    let line = "agy -i -c";
    assert_eq!(resume::command_without_agy_resume(line), line);
}

/// A long option of agy's with one dash is that option.
#[test]
fn agys_long_options_may_have_one_dash() {
    for line in [
        "agy -model x",
        "agy -mode plan",
        "agy -add-dir ../lib",
        "agy -model=x --sandbox",
    ] {
        assert!(!held(line), "{line}: held");
        let known = resume::without_prompt(line, &AGY);
        assert_eq!(known.as_deref(), Some(line), "a value went");
    }
    assert!(held("agy -model x \"fix it\""));
    assert!(held("agy -print \"fix it\""));
    let line = "agy -conversation abc -mode plan";
    assert_eq!(resume::command_without_agy_resume(line), "agy -mode plan");
}

/// `-r` and `--resume` are agy's `--conversation` by other names.
#[test]
fn agys_other_names_for_its_conversation_are_read() {
    use resume::{agy_conversation_in_command, command_without_agy_resume};
    for flag in ["-r abc", "-r=abc", "--resume abc", "--resume=abc"] {
        let line = format!("agy {flag} --mode plan");
        assert_eq!(
            agy_conversation_in_command(&line).as_deref(),
            Some("abc"),
            "{line}"
        );
        assert_eq!(command_without_agy_resume(&line), "agy --mode plan");
    }
}
