//! The one tab a copy of a session saved elsewhere starts though spyc didn't
//! build its command (#1848): the person's own shell, its saved command exactly
//! `$SHELL` or `$SHELL`'s bare name, with nothing else on the line once spaces
//! are trimmed from both ends. spyc parses no argument: anything else is held.
//!
//! What a copy starts by itself, that shell or a tab spyc built, is found in
//! spyc's own environment: the shell is this machine's `$SHELL` path, and a
//! built tab's program is looked up on spyc's own `PATH`, never on the one
//! the copy's project saved with `:setenv -p` where it ran. The tab records
//! what it started, so `^a R` and a save run the same. Either, and its
//! restarts, gets this machine's environment and none of the variables the
//! project saved where it ran: the copy's project starts with none of them, and
//! a held tab alone keeps them ([`start_env`]). It runs through this machine's
//! `$SHELL` ([`wrapper`]), which is also its `SHELL`.
//!
//! A copy of a session another spyc on this process table still has holds
//! those tabs too (#1997), since their programs run on in the original, but
//! no agent's, which starts fresh, unless its command gives the agent a
//! prompt or runs it once, as its profile reads it, which the original has done
//! already, or goes to a session of the agent's that the original may have
//! open. It starts what it does start as any restore does, in the environment
//! its project saved here ([`CopyOf::elsewhere`], [`CopyOf::holds`]).

use crate::pane::earlier::Earlier;
use crate::state::sessions::{AgentKind, Manifest, SavedTab, Taken};

/// What a restore is a copy of: where the original may still run, as a
/// person is told it, and whether that is another process table.
pub(super) struct CopyOf {
    pub(super) host: String,
    /// Saved on another process table (#1848): what the copy starts runs in
    /// this machine's environment, not the one saved there, and an agent spyc
    /// didn't build is held too.
    pub(super) elsewhere: bool,
    /// Made because no claim on the session could be (`Taken::Unclaimed`,
    /// #2476), so its programs may run on with no spyc: each tab's record
    /// keeps the original's, and nothing starts beside it.
    pub(super) unclaimed: bool,
}

impl CopyOf {
    /// Whether this copy leaves `tab` unstarted: one that [`waits_in_a_copy`],
    /// but in a copy of a session running here an agent's tab, which starts
    /// fresh whoever built its command (#1997), unless it is
    /// [`Self::holds_an_agent`].
    pub(super) fn holds(&self, tab: &SavedTab, shell: Option<&str>) -> bool {
        waits_in_a_copy(tab, shell)
            && (self.elsewhere
                || !tab.is_an_agents()
                || crate::agent::resume::fresh_start_gives_a_prompt(tab)
                || crate::agent::resume::goes_to_a_session(tab))
    }

    /// Whether this copy of a session running here holds `tab`, an agent's,
    /// because its fresh start gives the agent a prompt or runs it once,
    /// which the original has done: two agents would do one job in one folder.
    /// Where spyc can't tell, it holds: a held tab costs a `^a R`, a prompt
    /// sent twice can't be taken back. So it does where the command goes to a
    /// session of the agent's by name, which would then be open twice.
    pub(super) fn holds_an_agent(&self, tab: &SavedTab, shell: Option<&str>) -> bool {
        !self.elsewhere && tab.is_an_agents() && self.holds(tab, shell)
    }

    /// Whether this copy, made without a claim, holds `tab` whoever built its
    /// command: the original's program, or what that left, may still run
    /// (#2476).
    pub(super) fn holds_beside_the_original(&self, tab: &SavedTab) -> bool {
        self.unclaimed && may_run_on(tab)
    }
}

/// Whether what `tab`'s record names, or doesn't, may still run.
pub(super) fn may_run_on(tab: &SavedTab) -> bool {
    Earlier::of_saved(tab).shown_ended().is_err()
}

/// What a restore of `manifest` is a copy of, when it is one: a session
/// saved on another process table (#1848), or one another spyc here has or may
/// have, as `taken` says (#1997), named by the host its record gives, else
/// this one's.
pub(super) fn copy_of(manifest: &Manifest, taken: Option<Taken>) -> Option<CopyOf> {
    use crate::proc_group::table;
    if manifest.saved_elsewhere() {
        return Some(CopyOf {
            host: manifest.process_table.named(),
            elsewhere: true,
            unclaimed: false,
        });
    }
    taken.map(|taken| CopyOf {
        host: (manifest.process_table.host.clone())
            .or_else(|| table::here().host.map(|host| table::shown_host(&host)))
            .unwrap_or_else(|| "this machine".to_owned()),
        elsewhere: false,
        unclaimed: taken == Taken::Unclaimed,
    })
}

/// Whether a copy of a session saved elsewhere leaves `tab` unstarted (#1848):
/// every tab whose record doesn't say spyc built its command
/// (`SavedTab::built_by_spyc`), since what it runs may still run where it was
/// saved, except the person's own shell: a command exactly `shell`, this
/// machine's `$SHELL`, or its bare name ([`is_the_users_shell`]). spyc reads no
/// command's arguments. A copy of a session running here holds fewer
/// ([`CopyOf::holds`]).
pub(super) fn waits_in_a_copy(tab: &SavedTab, shell: Option<&str>) -> bool {
    !tab.built_by_spyc && !is_the_users_shell(&tab.command, shell)
}

/// What a tab [`waits_in_a_copy`] says, of a session whose original may run
/// on `host`. An agent's says what `^a R` does with a conversation: it starts
/// the saved command as it is, which seldom names one, since a save keeps an
/// agent's conversation beside its command.
pub(super) fn unstarted_in_a_copy(host: &str, tab: &SavedTab) -> String {
    use crate::agent::as_saved::{AsSaved, as_saved};
    use crate::agent::resume::fresh_start_gives_a_prompt;
    if !tab.is_an_agents() {
        return format!(
            "spyc: this is a copy, so this tab's program wasn't started.\n\
             The original may still run on {host}.\n\n^a R starts it.\n"
        );
    }
    let does = match as_saved(tab) {
        AsSaved::GoesOn => {
            "^a R starts it as saved, which continues a conversation\n\
             the original may still be using. A fresh agent is a new tab."
        }
        AsSaved::Unknown => {
            "^a R starts it as saved, which may go on in a conversation\n\
             the original is still using. A fresh agent is a new tab."
        }
        AsSaved::Afresh if fresh_start_gives_a_prompt(tab) => {
            "^a R starts it afresh, which sends any prompt again."
        }
        AsSaved::Afresh => "^a R starts it afresh, in a new conversation.",
    };
    format!(
        "spyc: this is a copy, so this tab's agent wasn't started.\n\
         The original may still run on {host}.\n\n{does}\n"
    )
}

/// What `tab`, held by a copy [`CopyOf::unclaimed`], says: why it is one,
/// how the session itself comes back, and what `^a R` does. It offers no way
/// to end what the original runs.
pub(super) fn unstarted_unclaimed(host: &str, tab: &SavedTab) -> String {
    let (what, sends) = if tab.is_an_agents() {
        ("agent", ",\nand sends any prompt again")
    } else {
        ("program", "")
    };
    let earlier = Earlier::of_saved(tab);
    let runs = match earlier {
        Earlier::Ran { program, .. } if crate::pane::jar::program_runs(program) => "still runs",
        _ => "may still run",
    };
    let restart = if matches!(earlier, Earlier::Unknown { .. }) {
        format!("^a R can't start this tab, as nothing shows whether\nthat {what} has ended.")
    } else {
        format!("^a R starts this tab once the original's {what} has ended{sends}.")
    };
    format!(
        "spyc: this is a copy, so this tab's {what} wasn't started.\n\
         spyc couldn't write its claim on the session, whose own\n\
         {what} {runs} on {host}.\n\n\
         To take the session back, quit, then run spyc -r once\n\
         spyc's state folder can be written to.\n\
         {restart}\n"
    )
}

/// What `tab`, an agent's a copy of a session running on `host`, this
/// machine, held says ([`CopyOf::holds_an_agent`]): `^a R` starts its agent
/// fresh, which sends any prompt again. It says "may", since spyc also holds
/// a command it can't tell.
pub(super) fn unstarted_agent(host: &str, tab: &SavedTab) -> String {
    use crate::agent::resume::{fresh_start_gives_a_prompt, goes_to_a_session};
    if goes_to_a_session(tab) && !fresh_start_gives_a_prompt(tab) {
        return format!(
            "spyc: this is a copy, so this tab's agent wasn't started.\n\
             The original runs on {host}, and this command may go to\n\
             a session of the agent's that it has open.\n\n\
             ^a R starts it as saved.\n"
        );
    }
    format!(
        "spyc: this is a copy, so this tab's agent wasn't started.\n\
         The original runs on {host}, and this command may give\n\
         its agent a prompt, or run it once.\n\n\
         ^a R starts it, which sends any prompt again.\n"
    )
}

/// `$SHELL` as spyc's own environment has it on the machine the copy opens
/// on. Never a project's `:setenv` (`crate::envset::var`): a restored
/// project's comes from the machine it was saved on.
#[cfg(not(test))]
pub(super) fn login_shell() -> Option<String> {
    std::env::var("SHELL").ok()
}

/// Under test, the `$SHELL` [`with_login_shell`] set, else none.
#[cfg(test)]
pub(super) fn login_shell() -> Option<String> {
    LOGIN_SHELL.with(|shell| shell.borrow().clone())
}

/// Whether `command`, trimmed of spaces at both ends, is exactly `shell` or
/// its bare name (its last path component). An unset or empty `shell`
/// matches nothing, and neither does an empty command.
pub(super) fn is_the_users_shell(command: &str, shell: Option<&str>) -> bool {
    let Some(shell) = shell.filter(|shell| !shell.is_empty()) else {
        return false;
    };
    let command = command.trim_matches(' ');
    let bare = shell.rsplit('/').next().unwrap_or(shell);
    !command.is_empty() && (command == shell || command == bare)
}

/// Whether `tab` runs a command (#2788), which may be one to run once, as a
/// deploy is: neither an agent, by itself or behind a `cd`, nor a bare shell,
/// which does nothing by itself. What spyc can't tell is a command.
pub(in crate::app) fn runs_a_command(tab: &SavedTab) -> bool {
    !tab.is_an_agents()
        && tab.launches() == AgentKind::Other
        && !crate::agent::behind_a_shell::only_starts_an_agent(&tab.command)
        && !crate::shell::is_a_bare_shell(&tab.command)
        && !is_the_users_shell(&tab.command, login_shell().as_deref())
}

/// The command a copy starts for `tab`, which it doesn't hold, whose plan
/// runs `command`: the person's shell as `shell`, else `command` with its
/// program word found on spyc's own `PATH` (`crate::mcp::find_on_path`). A
/// program word with a `/` in it is run as written. `None` when the program
/// isn't found here, and the copy holds the tab.
pub(super) fn started_here(
    command: &str,
    tab: &crate::state::sessions::SavedTab,
    shell: Option<&str>,
) -> Option<String> {
    use crate::shell::assignments::{program_word, split_assignments};
    if is_the_users_shell(&tab.command, shell) {
        return found_here(shell?).map(|shell| crate::shell::shell_quote(&shell));
    }
    let (assignments, rest) = split_assignments(command);
    let program = program_word(rest)?;
    let rest = rest.strip_prefix(program)?;
    let program = if program.contains('/') {
        program.to_owned()
    } else {
        crate::shell::shell_quote(&found_here(program)?)
    };
    Some(if assignments.is_empty() {
        format!("{program}{rest}")
    } else {
        format!("{assignments} {program}{rest}")
    })
}

/// The shell that runs what a copy starts by itself
/// (`crate::shell::pane_invocation`): `shell`, this machine's `$SHELL`, as
/// [`found_here`] finds it, else `/bin/sh`, as when no `$SHELL` is set.
pub(super) fn wrapper(shell: Option<&str>) -> String {
    shell
        .filter(|shell| !shell.is_empty())
        .and_then(found_here)
        .unwrap_or_else(|| "/bin/sh".to_owned())
}

/// The variables a tab starts with beside spyc's own, and the shell that runs
/// its command in place of the project's `$SHELL`, by `start`: `env`'s, the
/// project's, for most; for what a copy starts by itself and its restarts,
/// `env`'s too (a copy's project has none of the variables saved where it
/// ran), with this machine's `$SHELL` running the command and as `SHELL`;
/// for a held tab, the variables its project saved, through their `$SHELL`.
pub(in crate::app) fn start_env(
    env: &crate::envset::ProjectEnv,
    start: &crate::pane::tabs::StartEnv,
) -> (Vec<(String, String)>, Option<String>) {
    use crate::pane::tabs::StartEnv;
    match start {
        StartEnv::Project => (env.pairs(), None),
        StartEnv::Saved(pairs) => (pairs.clone(), None),
        StartEnv::Here(here) => {
            let pairs = env
                .pairs()
                .into_iter()
                .filter(|(name, _)| name != "SHELL")
                .chain((!here.is_empty()).then(|| ("SHELL".to_owned(), here.clone())))
                .collect();
            (pairs, Some(wrapper(Some(here))))
        }
    }
}

impl crate::app::App {
    /// [`start_env`] for a start in the active project.
    pub(in crate::app) fn start_env_of(
        &self,
        start: &crate::pane::tabs::StartEnv,
    ) -> (Vec<(String, String)>, Option<String>) {
        start_env(&self.state.active_project().env, start)
    }
}

/// `program` as spyc's own environment finds it: a path with a `/` as it
/// is, a bare name on spyc's own `PATH`.
fn found_here(program: &str) -> Option<String> {
    if program.contains('/') {
        return Some(program.to_owned());
    }
    crate::mcp::find_on_path(program)?
        .into_os_string()
        .into_string()
        .ok()
}

#[cfg(test)]
thread_local! {
    static LOGIN_SHELL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Run `run` with `shell` as this machine's `$SHELL`, as the restore reads
/// it. A test that sets none reads none.
#[cfg(test)]
pub(in crate::app) fn with_login_shell<T>(shell: Option<&str>, run: impl FnOnce() -> T) -> T {
    let previous = LOGIN_SHELL.with(|value| value.replace(shell.map(str::to_owned)));
    let _reset = std::mem::DropGuard::new(previous, |previous| {
        LOGIN_SHELL.with(|value| *value.borrow_mut() = previous);
    });
    run()
}

#[cfg(test)]
mod tests {
    use super::{CopyOf, is_the_users_shell, runs_a_command, started_here};

    /// #2788: an agent and a shell start again however they are started; a
    /// command, and what spyc can't tell from one, waits for the user.
    #[test]
    fn an_agent_behind_a_cd_or_a_hint_is_no_command() {
        use serde_json::json;
        for (command, more, runs_one) in [
            ("claude", json!({"agent_kind": "claude"}), false),
            ("./start-it", json!({"agent_hint": "claude"}), false),
            ("npx @openai/codex", json!({"agent_hint": "codex"}), false),
            ("cd api && claude", json!({}), false),
            ("sh -c 'cd api && exec codex -m o3'", json!({}), false),
            ("env A=1 claude", json!({}), false),
            ("bash -l", json!({}), false),
            ("make deploy && claude", json!({}), true),
            ("./start-it", json!({}), true),
            ("npm run dev", json!({}), true),
        ] {
            let mut tab = json!({"command": command, "label": "x", "cwd": "/"});
            let fields = tab.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            let tab = serde_json::from_value(tab).unwrap();
            assert_eq!(runs_a_command(&tab), runs_one, "{command:?}");
        }
    }

    /// #1997: a copy of a session running here starts every agent's tab,
    /// one an older spyc recorded only by its conversation and a wrapper
    /// known by its hint included, whoever built its command; a copy of a
    /// session saved elsewhere holds each spyc didn't build (#1848). Both
    /// hold a plain program, and start the person's shell and what spyc built.
    #[test]
    fn a_copy_of_a_session_running_here_holds_plain_programs_and_no_agent() {
        use serde_json::json;
        let rows = [
            ("claude", json!({"agent_kind": "claude"}), false, true),
            ("codex", json!({"agent_kind": "codex"}), false, true),
            ("claude", json!({"claude_session_id": "x"}), false, true),
            ("npx", json!({"agent_hint": "codex"}), false, true),
            ("make watch", json!({}), true, true),
            ("zsh -l", json!({}), true, true),
            ("zsh", json!({}), false, false),
            ("make watch", json!({"built_by_spyc": true}), false, false),
        ];
        check_rows(&rows);
    }

    /// A copy of a session running here holds an agent's tab whose command, as
    /// it would start fresh, gives its agent a prompt, runs it once, or has a
    /// word spyc can't tell from one; one with only flags, or none, still
    /// starts. A wrapper's words aren't its agent's, so any word holds it. A
    /// copy of a session saved elsewhere holds them all, and a tab spyc built
    /// starts in both.
    #[test]
    fn a_copy_of_a_session_running_here_holds_an_agent_given_a_prompt() {
        use serde_json::json;
        let claude = || json!({"agent_kind": "claude"});
        let agy = || json!({"agent_kind": "agy"});
        let zot = || json!({"agent_kind": "zot"});
        let rows = [
            ("claude 'fix the tests'", claude(), true, true),
            ("claude \"fix the tests\"", claude(), true, true),
            ("claude fix", claude(), true, true),
            ("claude -p", claude(), true, true),
            ("claude --print", claude(), true, true),
            ("claude --model opus -p", claude(), true, true),
            ("claude -p --model opus", claude(), true, true),
            ("claude --model opus", claude(), false, true),
            ("claude --model 'opus x'", claude(), false, true),
            ("claude --model=opus", claude(), false, true),
            ("claude --model opus fix", claude(), true, true),
            ("FOO='a b' claude --model opus", claude(), false, true),
            ("FOO=1 claude fix", claude(), true, true),
            ("/opt/bin/claude fix", claude(), true, true),
            ("claude --", claude(), false, true),
            ("claude -- fix", claude(), true, true),
            ("claude -- --model", claude(), true, true),
            ("claude --verbose", claude(), false, true),
            ("claude --frobnicate", claude(), false, true),
            ("claude --frobnicate fix", claude(), true, true),
            ("claude --resume", claude(), false, true),
            ("claude --resume abc", claude(), false, true),
            ("claude --resume abc --model opus", claude(), false, true),
            ("claude --resume abc fix", claude(), true, true),
            ("claude -c fix", claude(), true, true),
            ("claude 'unclosed", claude(), true, true),
            ("claude $(cat prompt)", claude(), true, true),
            ("claude", claude(), false, true),
            ("claude", json!({"claude_session_id": "x"}), false, true),
            ("claude fix", json!({"claude_session_id": "x"}), true, true),
            ("agy 'fix the tests'", agy(), true, true),
            ("agy --print", agy(), true, true),
            ("agy -p", agy(), true, true),
            ("agy --mode plan", agy(), false, true),
            ("agy -m plan", agy(), false, true),
            ("agy --conversation abc", agy(), false, true),
            ("agy -c fix", agy(), true, true),
            ("agy", agy(), false, true),
            ("zot 'fix the tests'", zot(), true, true),
            ("zot -p", zot(), true, true),
            ("zot --print", zot(), true, true),
            ("zot --model gpt-5", zot(), false, true),
            ("zot --session /tmp/s --continue", zot(), false, true),
            ("zot -r fix", zot(), true, true),
            ("zot", zot(), false, true),
            ("npx x", json!({"agent_hint": "codex"}), true, true),
            ("npx --yes", json!({"agent_hint": "claude"}), false, true),
            ("npx x", json!({"agent_hint": "claude"}), true, true),
            (
                "claude fix",
                json!({"agent_kind": "claude", "built_by_spyc": true}),
                false,
                false,
            ),
        ];
        check_rows(&rows);
    }

    /// claude's options that take several values take every word up to the
    /// next option, so none of those is a prompt and the agent starts; a
    /// word past the next option, past `--`, or after the `--option=value`
    /// form is held as any other is. So is one behind a resume, which the
    /// fresh command drops, leaving the word to the option before it.
    #[test]
    fn a_copy_of_a_session_running_here_starts_an_agent_given_several_values() {
        let claude = || serde_json::json!({"agent_kind": "claude"});
        let several = [
            "--add-dir",
            "--allowedTools",
            "--allowed-tools",
            "--disallowedTools",
            "--disallowed-tools",
            "--betas",
            "--file",
            "--mcp-config",
            "--tools",
            "--channels",
        ];
        for option in several {
            let row = |rest: &str, here| (format!("claude {option}{rest}"), here);
            let rows = [
                row(" a", false),
                row(" a b", false),
                row(" a b 'c d'", false),
                row(" a b --model opus", false),
                row(" a b --verbose", false),
                row("=a", false),
                row(" a b -- 'fix it'", true),
                row(" a --model opus 'fix it'", true),
                row(" a b --verbose 'fix it'", true),
                row(" a b -p", true),
                row("=a 'fix it'", true),
                row(" a -c 'fix it'", true),
                row(" a --resume abc 'fix it'", true),
            ];
            for (command, here) in &rows {
                check_rows(&[(command.as_str(), claude(), *here, true)]);
            }
        }
        check_rows(&[
            (
                "claude --plugin-dir a --plugin-dir b",
                claude(),
                false,
                true,
            ),
            (
                "claude --plugin-url a --plugin-url b",
                claude(),
                false,
                true,
            ),
            ("claude --plugin-dir a 'fix it'", claude(), true, true),
            ("claude --plugin-url a 'fix it'", claude(), true, true),
            ("claude --resume 'fix it'", claude(), false, true),
            ("claude --resume 'fix it' now", claude(), true, true),
        ]);
    }

    /// A quoted value is one word to a copy too, whatever it holds, and a
    /// prompt behind any spelling of a resume is still a prompt. A word after
    /// `--resume` is what claude looks for, with a blank in it too.
    #[test]
    fn a_copy_of_a_session_running_here_reads_a_quoted_word_whole() {
        for (command, here) in [
            (r#"claude --allowedTools "Bash(git commit -c *)""#, false),
            (r#"claude --disallowedTools "Bash(rm -r *)""#, false),
            (r#"claude --append-system-prompt "-reply in French""#, false),
            ("claude --resume=abc", false),
            ("claude --resume=abc 'fix it'", true),
            ("claude -rabc 'fix it'", true),
            ("claude -cr abc 'fix it'", true),
            ("claude --fork-session 'fix it'", true),
            ("claude -r 'fix it'", false),
            ("claude -r 'fix it' now", true),
            ("claude --resume 'fix it' --model opus", false),
        ] {
            let claude = serde_json::json!({"agent_kind": "claude"});
            check_rows(&[(command, claude, here, true)]);
        }
    }

    /// An option of claude's that takes one value leaves a word after that a
    /// prompt, and so does one whose value is optional. One that starts a cloud
    /// session holds the tab in every form.
    #[test]
    fn a_copy_of_a_session_running_here_starts_an_agent_given_one_value() {
        let claude = || serde_json::json!({"agent_kind": "claude"});
        let one = [
            "--effort",
            "-n",
            "--name",
            "--debug-file",
            "--autocompact",
            "--system-prompt-snapshot",
            "--permission-prompts",
            "--remote-control-session-name-prefix",
            "--session-id",
        ];
        for option in one {
            for (rest, here) in [
                (" a", false),
                ("=a", false),
                (" a --verbose", false),
                (" a 'fix it'", true),
                ("=a 'fix it'", true),
            ] {
                let command = format!("claude {option}{rest}");
                check_rows(&[(command.as_str(), claude(), here, true)]);
            }
        }
        check_rows(&[
            ("claude --cloud", claude(), true, true),
            ("claude --cloud 'fix it'", claude(), true, true),
            ("claude --cloud='fix it'", claude(), true, true),
            ("claude --environment a", claude(), true, true),
            ("claude --environment=a", claude(), true, true),
            ("claude --debug", claude(), false, true),
            ("claude --debug=api", claude(), false, true),
            ("claude --debug api", claude(), false, true),
            ("claude --debug api 'fix it'", claude(), true, true),
        ]);
    }

    /// A command that goes to a session of its agent's by name, which the
    /// original may have open, is held; one that names the session it would
    /// start starts without the name, and a command on no session starts.
    #[test]
    fn a_copy_of_a_session_running_here_goes_to_no_session_the_original_has() {
        let claude = || serde_json::json!({"agent_kind": "claude"});
        let zot = || serde_json::json!({"agent_kind": "zot"});
        check_rows(&[
            ("claude attach 7c5dcf5d", claude(), true, true),
            ("claude --verbose attach 7c5dcf5d", claude(), true, true),
            ("cd api && claude attach 7c5dcf5d", claude(), true, true),
            ("claude respawn 7c5dcf5d", claude(), true, true),
            ("claude stop 7c5dcf5d", claude(), true, true),
            ("claude kill 7c5dcf5d", claude(), true, true),
            ("claude rm 7c5dcf5d", claude(), true, true),
            ("claude logs 7c5dcf5d", claude(), false, true),
            ("claude agents", claude(), false, true),
            ("claude mcp get attach", claude(), false, true),
            ("claude --model attach", claude(), false, true),
            ("zot -s chatty-lake", zot(), false, true),
            ("zot --session-name=chatty-lake", zot(), false, true),
            ("zot -s chatty-lake 'fix it'", zot(), true, true),
            ("zot --new-option -schatty-lake", zot(), true, true),
            ("zot --continuous a.sock", zot(), true, true),
            (
                "zot --continuous=a.sock --continuous-workspace main",
                zot(),
                true,
                true,
            ),
            (
                "zot --continuous a.sock --continuous-conversation abc",
                zot(),
                true,
                true,
            ),
        ]);
    }

    /// Each row's tab, `(command, marks, held here, held elsewhere)`, is
    /// held as it says by a copy of a session running here and by one of a
    /// session saved elsewhere.
    fn check_rows(rows: &[(&str, serde_json::Value, bool, bool)]) {
        use serde_json::json;
        for (command, marks, here, there) in rows {
            let mut tab = json!({"command": command, "label": "t", "cwd": "/tmp"});
            let fields = tab.as_object_mut().expect("a tab is an object");
            fields.extend(marks.as_object().expect("marks are an object").clone());
            let tab = serde_json::from_value(tab).expect("a tab reads");
            for (elsewhere, held) in [(false, here), (true, there)] {
                let copy = CopyOf {
                    host: "h".into(),
                    elsewhere,
                    unclaimed: false,
                };
                assert_eq!(
                    copy.holds(&tab, Some("/bin/zsh")),
                    *held,
                    "{command:?} with {marks}, elsewhere {elsewhere}"
                );
            }
        }
    }

    /// #1848: with `$SHELL` `/bin/zsh`, `zsh` and `/bin/zsh`, spaces around
    /// them or not, are the person's shell; a shell with arguments, a second
    /// command, another shell, a path that differs or a part of the name are
    /// not.
    #[test]
    fn only_shell_or_its_bare_name_alone_is_the_users_shell() {
        let shell = Some("/bin/zsh");
        for command in ["zsh", "/bin/zsh", " zsh ", "  /bin/zsh"] {
            assert!(
                is_the_users_shell(command, shell),
                "{command:?} with $SHELL /bin/zsh was held"
            );
        }
        let held = [
            "zsh -l",
            "/bin/zsh -i",
            "bash",
            "/usr/local/bin/zsh",
            "bin/zsh",
            "zsh;ls",
            "zs",
            "z",
            "zshx",
            "sh",
            "",
            "   ",
        ];
        for command in held {
            assert!(
                !is_the_users_shell(command, shell),
                "{command:?} with $SHELL /bin/zsh started"
            );
        }
    }

    /// An unset or empty `$SHELL` matches nothing, an empty command included.
    #[test]
    fn no_shell_set_matches_nothing() {
        for shell in [None, Some("")] {
            for command in ["zsh", "/bin/zsh", "", " ", "sh"] {
                assert!(
                    !is_the_users_shell(command, shell),
                    "{command:?} with $SHELL {shell:?} started"
                );
            }
        }
    }

    /// With `$SHELL` `/bin/sh`, only `sh` or `/bin/sh` with spaces around
    /// them start. Any other whitespace, a NUL, another case or script, another
    /// spelling of the same path, `$SHELL` written out, quoting, an argument or
    /// an operator holds the tab: the compare is of the exact text.
    #[test]
    fn only_the_exact_text_of_the_shell_starts() {
        let shell = Some("/bin/sh");
        for command in ["sh", "/bin/sh", " sh ", "   /bin/sh", "sh   "] {
            assert!(
                is_the_users_shell(command, shell),
                "{command:?} with $SHELL /bin/sh was held"
            );
        }
        let held = [
            "\tsh",
            "sh\t",
            "sh\n",
            "\nsh",
            "sh\r",
            "sh\r\n",
            "\u{a0}sh",
            "sh\u{a0}",
            "sh\u{0}",
            "\u{0}sh",
            "/bin/sh\u{0}",
            "\u{0455}h",
            "\u{ff53}\u{ff48}",
            "SH",
            "Sh",
            "sH",
            "/BIN/SH",
            "/usr/bin/sh",
            "/bin//sh",
            "//bin/sh",
            "/bin/./sh",
            "/bin/../bin/sh",
            "./sh",
            "sh/",
            "/bin/sh/",
            "bin/sh",
            "$SHELL",
            "${SHELL}",
            "\"$SHELL\"",
            "exec sh",
            "exec /bin/sh",
            "\"sh\"",
            "'sh'",
            "sh\\",
            "\\sh",
            "-sh",
            "sh -",
            "sh -i",
            "sh -l",
            "sh;",
            "sh &",
            "sh|cat",
            "sh #",
            "sh\u{200b}",
            "\u{200b}sh",
            "\u{feff}sh",
            "sh\u{3000}",
            "sh\u{2028}",
            "s h",
            "sh\u{301}",
            "dash",
            "bash",
            "zsh",
            "",
            " ",
            "\t",
            "\u{0}",
        ];
        for command in held {
            assert!(
                !is_the_users_shell(command, shell),
                "{command:?} with $SHELL /bin/sh started"
            );
        }
    }

    /// Whatever `$SHELL` is, a command starts only when, trimmed of spaces,
    /// it is `$SHELL` or its bare name, and an empty one never does.
    #[test]
    fn an_odd_shell_starts_only_itself_or_its_bare_name() {
        let shells = [
            "/bin/sh ",
            " /bin/sh",
            "sh",
            "./sh",
            "bin/sh",
            "/bin/sh/",
            "/",
            "//",
            "/bin/",
            "/bin/sh -l",
            "/bin/sh\n",
            "SH",
            "/usr/bin/sh",
        ];
        let commands = [
            "sh",
            "/bin/sh",
            "/bin/sh ",
            " sh",
            "./sh",
            "bin/sh",
            "/bin/sh/",
            "/",
            "//",
            "",
            "-l",
            "sh -l",
            "/bin/sh -l",
            "SH",
        ];
        for shell in shells {
            let bare = shell.rsplit('/').next().unwrap_or(shell);
            for command in commands {
                let trimmed = command.trim_matches(' ');
                let starts = is_the_users_shell(command, Some(shell));
                assert_eq!(
                    starts,
                    !trimmed.is_empty() && (trimmed == shell || trimmed == bare),
                    "{command:?} with $SHELL {shell:?}"
                );
            }
        }
    }

    fn saved(command: &str) -> crate::state::sessions::SavedTab {
        serde_json::from_value(serde_json::json!({"command": command, "label": "t", "cwd": "/tmp"}))
            .expect("a tab reads")
    }

    /// #1848: what a copy starts by itself is found in spyc's own
    /// environment. The person's shell starts as `$SHELL`'s path; a built
    /// tab's program word is looked up on spyc's own `PATH`, its assignments
    /// and arguments kept; a program written with a `/` runs as written; and
    /// a program not found here starts nothing.
    #[test]
    fn a_copy_starts_what_spycs_own_environment_finds() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical tempdir");
        for name in ["claude", "zsh"] {
            crate::fork_lock::write_program(dir.join(name), "#!/bin/sh\n")
                .expect("write a program");
        }
        let found = |name: &str| dir.join(name).display().to_string();
        crate::mcp::with_search_path(&dir, || {
            for words in ["zsh", "  zsh ", "/bin/zsh"] {
                assert_eq!(
                    started_here(words, &saved(words), Some("/bin/zsh")).as_deref(),
                    Some("/bin/zsh"),
                    "the shell saved as {words:?}"
                );
            }
            assert_eq!(
                started_here("zsh", &saved("zsh"), Some("zsh")),
                Some(found("zsh")),
                "a $SHELL with no directory"
            );
            let built = [
                ("claude", String::new()),
                ("claude --model opus", " --model opus".to_owned()),
            ];
            for (command, rest) in built {
                assert_eq!(
                    started_here(command, &saved("claude --resume"), None),
                    Some(format!("{}{rest}", found("claude"))),
                    "{command:?}"
                );
            }
            assert_eq!(
                started_here("FOO=1 claude -c", &saved("x"), None),
                Some(format!("FOO=1 {} -c", found("claude")))
            );
            assert_eq!(
                started_here("/opt/x/claude --resume", &saved("x"), None).as_deref(),
                Some("/opt/x/claude --resume")
            );
            for missing in ["codex", "'claude'", "", "   "] {
                assert_eq!(
                    started_here(missing, &saved("x"), None),
                    None,
                    "{missing:?} started"
                );
            }
        });
    }

    /// A `$SHELL` with no directory is its own bare name; one ending in `/`
    /// has none, and an empty command still doesn't match it.
    #[test]
    fn a_shell_with_no_directory_or_a_trailing_slash() {
        assert!(is_the_users_shell("zsh", Some("zsh")));
        assert!(!is_the_users_shell("/bin/zsh", Some("zsh")));
        assert!(is_the_users_shell("/bin/zsh/", Some("/bin/zsh/")));
        assert!(!is_the_users_shell("", Some("/bin/zsh/")));
        assert!(!is_the_users_shell("zsh", Some("/bin/zsh/")));
    }
}
