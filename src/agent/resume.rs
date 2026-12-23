//! Pure resume-flag parsing for the agent profiles.
//!
//! These helpers strip a CLI's resume/continue flags from a saved command
//! line (so session restore can re-derive a clean baseline) and parse
//! `agy --list-sessions` output. They are pure decisions with no
//! `App` or OS dependency — they live here, next to the `AgentProfile` impls
//! that call them, rather than in `crate::app` (MVU Stage 4: the agent layer
//! shouldn't reach back up into `app` for its own behaviour).

/// Whether `tab`'s command is a wrapper around its agent (#610): its
/// `[[pane.tab]] agent` hint names an agent the command itself isn't.
fn is_wrapper(tab: &crate::state::sessions::SavedTab) -> bool {
    tab.agent_hint
        .is_some_and(|kind| super::detect(&tab.command).kind() != kind)
}

/// `tab`'s command as a restore that starts it fresh spawns it: without any
/// resume an older save kept in it. A wrapper's is relaunched as written.
pub fn fresh_command(tab: &crate::state::sessions::SavedTab) -> String {
    if is_wrapper(tab) {
        tab.command.clone()
    } else {
        super::profile_for(tab.effective_kind()).command_without_resume(&tab.command)
    }
}

/// Modern saves with an unresolved Codex home cannot adopt a new launch home.
/// Legacy saves retain their inherited-home compatibility. A claude tab's
/// conversation is looked for in the home it was saved with, else in
/// `claude_home`, spyc's own.
pub fn reconstruct_saved_tab(
    tab: &crate::state::sessions::SavedTab,
    cwd: &std::path::Path,
    claude_home: Option<&std::path::Path>,
) -> super::RestorePlan {
    let claude_home = tab.claude_home.as_deref().or(claude_home);
    // A wrapper's command is relaunched as written (#610): only claude, which
    // resumes by typing `/resume` rather than by a flag, gets its conversation
    // back; the others start fresh.
    if is_wrapper(tab) {
        let resume = if tab.effective_kind() == crate::state::sessions::AgentKind::Claude {
            super::profile_for(crate::state::sessions::AgentKind::Claude)
                .reconstruct_restore(
                    &tab.command,
                    tab.agent_session_id.as_deref(),
                    cwd,
                    claude_home,
                )
                .resume
        } else {
            super::ResumeAction::None
        };
        return super::RestorePlan {
            command: tab.command.clone(),
            resume,
        };
    }
    if tab.effective_kind() == crate::state::sessions::AgentKind::Codex
        && tab.codex_home_unresolved
        && tab.codex_home.is_none()
    {
        return super::RestorePlan {
            command: tab.command.clone(),
            resume: super::ResumeAction::Refuse {
                reason: "the saved Codex home was not captured; reopen this tab manually".into(),
            },
        };
    }
    super::profile_for(tab.effective_kind()).reconstruct_restore(
        &tab.command,
        tab.agent_session_id.as_deref(),
        cwd,
        claude_home,
    )
}

/// Strip claude's resume/continue flags from a command line. Used to derive a
/// fresh-session fallback when an automatic resume fails — we want to preserve
/// any other flags the user had on their original `claude` invocation but drop
/// the resume itself so the fallback doesn't fail for the same reason.
///
/// Handles all of claude's forms: `--resume`/`-r` (optional `[sessionId]`),
/// `--continue`/`-c` (no argument), and the `--fork-session` that turns either
/// into a branch — a saved fork resumes its own conversation. For
/// `--resume`/`-r` the following token is dropped **only** when it's an id, not
/// another flag — `claude --resume --verbose` must keep `--verbose` rather than
/// eating it.
///
/// A flag is a shell word of its own, written without quotes: a `-c` inside
/// `"Bash(git commit -c *)"` is that argument's text (#2009). Only the words
/// that go are cut out; the rest of the line, its quotes, blanks and escapes,
/// stays byte for byte. A flag joined to its value (`--resume=ID`, `-rID`,
/// `-cr ID`) is none of these words and stays, as it always has.
pub fn command_without_resume(cmd: &str) -> String {
    let words = shell_words(cmd);
    let mut goes = vec![false; words.len()];
    let mut i = 0;
    while i < words.len() {
        match &cmd[words[i].clone()] {
            "--resume" | "-r" => {
                goes[i] = true;
                // Drop an optional session-id argument too, but not a following
                // flag (a bare `--resume`/`-r` takes no id).
                if words
                    .get(i + 1)
                    .is_some_and(|n| !cmd[n.clone()].starts_with('-'))
                {
                    i += 1;
                    goes[i] = true;
                }
            }
            "--continue" | "-c" | "--fork-session" => goes[i] = true, // no argument to drop
            _ => {}
        }
        i += 1;
    }
    let mut out = String::with_capacity(cmd.len());
    let mut copied = 0;
    // Where the word before ends, once a word has been kept.
    let mut before = None;
    for (n, (word, goes)) in words.iter().zip(goes).enumerate() {
        match before {
            // The word goes with the blanks before it.
            Some(end) if goes => {
                out.push_str(&cmd[copied..end]);
                copied = word.end;
            }
            // Nothing kept before it: it goes with the blanks after it.
            None if goes => {
                copied = words.get(n + 1).map_or(cmd.len(), |next| next.start);
                continue;
            }
            _ => {}
        }
        before = Some(word.end);
    }
    out.push_str(&cmd[copied..]);
    if out.trim().is_empty() {
        "claude".to_string()
    } else {
        out
    }
}

/// The byte ranges of `cmd`'s shell words: split at blanks outside quotes
/// (`'…'`, `"…"`, `$'…'`) and escapes, each word with its quotes. An
/// unclosed quote runs to the end.
fn shell_words(cmd: &str) -> Vec<std::ops::Range<usize>> {
    #[derive(PartialEq)]
    enum Quote {
        Single,
        Double,
        AnsiC,
    }
    let mut words = Vec::new();
    let mut start = None;
    let mut quote = None;
    let mut chars = cmd.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match quote {
            Some(Quote::Single) => {
                if c == '\'' {
                    quote = None;
                }
            }
            Some(ref q) => match c {
                '\\' => {
                    chars.next();
                }
                '"' if *q == Quote::Double => quote = None,
                '\'' if *q == Quote::AnsiC => quote = None,
                _ => {}
            },
            None if c.is_whitespace() => {
                if let Some(start) = start.take() {
                    words.push(start..i);
                }
            }
            None => {
                start.get_or_insert(i);
                match c {
                    '\\' => {
                        chars.next();
                    }
                    '\'' => quote = Some(Quote::Single),
                    '"' => quote = Some(Quote::Double),
                    '$' if chars.peek().is_some_and(|&(_, n)| n == '\'') => {
                        chars.next();
                        quote = Some(Quote::AnsiC);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(start) = start {
        words.push(start..cmd.len());
    }
    words
}

/// Strip Codex's old conversation selector, preserving general options and
/// quoting. Unsupported commands remain verbatim for restore diagnostics.
pub fn command_without_codex_resume(cmd: &str) -> String {
    super::codex_command::baseline(cmd).unwrap_or_else(|_| cmd.to_string())
}

/// `^a F` for claude: a new session that starts from `sid`'s history. Goes
/// through the CLI flag, unlike restore's typed `/resume`, because the slash
/// command has no fork form.
pub fn claude_fork_command(cmd: &str, sid: &str) -> String {
    let mut base = command_without_resume(cmd);
    // Past a trailing newline the shell would take the flags for a second
    // command. An escaped blank is inside its word, so it stays.
    let end = shell_words(&base).last().map_or(0, |word| word.end);
    base.truncate(end);
    format!("{base} --resume {sid} --fork-session")
}

/// `^a F` for codex: `codex fork <uuid>` starts a new thread from `sid`'s.
pub fn codex_fork_command(cmd: &str, sid: &str) -> anyhow::Result<String> {
    super::codex_command::fork(cmd, sid)
}

/// The conversation an agy command resumes by id: `--conversation <id>` or
/// `--conversation=<id>`. `None` for `--continue`, which names none.
pub fn agy_conversation_in_command(cmd: &str) -> Option<String> {
    let mut parts = cmd.split_whitespace();
    while let Some(p) = parts.next() {
        if p == "--conversation" {
            return parts.next().map(String::from);
        }
        if let Some(id) = p.strip_prefix("--conversation=") {
            return Some(id.to_string());
        }
    }
    None
}

/// Strip Antigravity's resume selectors from a command line: `--conversation
/// <UUID>` and `--continue`, whose alias `-c` takes no value, so the argument
/// after it stays. Each also has its `--flag=value` spelling.
pub fn command_without_agy_resume(cmd: &str) -> String {
    let parts: Vec<&str> = cmd.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::with_capacity(parts.len());
    let mut skip_next = false;
    for p in parts {
        if skip_next {
            skip_next = false;
            continue;
        }
        if p == "--conversation" {
            skip_next = true;
            continue;
        }
        if p == "--continue" || p == "-c" {
            continue;
        }
        if ["--conversation=", "--continue=", "-c="]
            .iter()
            .any(|flag| p.starts_with(flag))
        {
            continue;
        }
        out.push(p);
    }
    let stripped = out.join(" ");
    if stripped.is_empty() {
        "agy".to_string()
    } else {
        stripped
    }
}

// ── resume-target resolution ──────────────────────────────────────
// These do fs / subprocess work (not pure like the strippers above) but
// take no `App` state — they read a pane's scrollback, walk the agent's
// session dirs, or shell out, all via args. They lived as associated fns on
// `App` purely by inertia; they belong with the profiles that call them.

/// Slack for the second-granularity clocks a pane's spawn time and claude's
/// own timestamps are compared on.
const PANE_CLOCK_SKEW_SECS: u64 = 5;

/// How long after its pane spawns claude can still be starting: the shell's
/// rc and claude's own startup, on a loaded machine.
const CLAUDE_STARTUP_SECS: u64 = 60;

/// Whether a claude process that started at `started` (epoch secs) can be the
/// one a pane spawned at `spawn` is running.
const fn started_with_pane(started: u64, spawn: u64) -> bool {
    started + PANE_CLOCK_SKEW_SECS >= spawn && started <= spawn + CLAUDE_STARTUP_SECS
}

/// Resolve the `claude --resume <token>` target to use on session save.
///
/// Multi-pane safety: when several Claude tabs share a cwd, we
/// can't blindly use "most-recent JSONL for this cwd" — they'd
/// all save the same ID and collapse onto a single conversation
/// at restore. The caller threads `pane_spawn_epoch_secs` and a
/// `claimed` set; the resolver picks a unique session record per
/// pane by matching `startedAt` to the pane's spawn time.
///
/// Strategy, in order:
/// 1. Read the exit-banner token from pane scrollback. If it's a
///    UUID, verify a JSONL exists for it under
///    `<home>/projects/<slug>/`, `home` being the tab's Claude home. Claude sometimes prints the
///    banner with a session ID it never persisted (e.g. user
///    `/clear`'d or `/resume`'d before exit), so an unconditional
///    trust leads to "No conversation found …" on restore. The
///    banner is unambiguously this pane, so it bypasses `claimed`.
/// 2. Walk `<home>/sessions/` records matching the cwd and started
///    around this pane's spawn, skip any already in `claimed`, and take
///    the one whose `startedAt` is closest: this pane's own claude. Its
///    conversation is the answer, or none if claude hasn't written it yet.
/// 3. Last-ditch, when no record matched: the most-recently-modified JSONL
///    in the project slug, if it was written since this pane started, isn't
///    already in `claimed`, and isn't a running claude's conversation.
///
/// Steps 2 and 3 used to consider only conversations already on disk, and
/// any age of one. Claude writes a conversation only with its first
/// message, so a pane saved before that took another pane's (#584).
pub fn resolve_claude_resume_target(
    pane: &crate::pane::Pane,
    cwd: &std::path::Path,
    pane_spawn_epoch_secs: u64,
    claimed: &std::collections::HashSet<String>,
    home: &std::path::Path,
) -> (Option<String>, Option<String>) {
    use crate::state::sessions as s;

    let resolved: (Option<String>, Option<String>) = (|| {
        let banner_lines = pane.recent_lines(200);
        if let Some(tok) = s::extract_claude_resume_token(&banner_lines) {
            if s::is_uuid(&tok) {
                if s::claude_jsonl_exists(home, cwd, &tok) {
                    let name = s::find_claude_session_name(home, &tok);
                    return (Some(tok), name);
                }
                // Banner UUID has no JSONL — fall through.
            } else if !tok.chars().any(char::is_control) {
                // Named sessions: claude resolves names itself, trust it —
                // but `tok` came from untrusted pane scrollback, so reject
                // control characters first. A spoofed banner with a newline
                // or ESC in the "token" would otherwise be typed verbatim as
                // `/resume <tok>` into the pane, injecting a second command
                // line or a terminal escape.
                return (Some(tok.clone()), Some(tok));
            }
        }

        // Step 2: this pane's own claude process, by spawn-time proximity.
        let records = s::find_claude_sessions(home, cwd);
        let running: std::collections::HashSet<String> =
            records.iter().map(|c| c.session_id.clone()).collect();
        let candidates: Vec<_> = records
            .into_iter()
            .filter(|c| started_with_pane(c.started_at_secs, pane_spawn_epoch_secs))
            .collect();
        if let Some(own) =
            s::pick_closest_unclaimed_session(candidates, pane_spawn_epoch_secs, claimed)
        {
            return if s::claude_jsonl_exists(home, cwd, &own.session_id) {
                (Some(own.session_id), own.name)
            } else {
                (None, None)
            };
        }

        // Step 3: final fallback. Unclaimed, so this pane never collapses
        // onto another pane's conversation; written since it started; and not
        // a running claude's, which step 2 would have matched were it ours.
        let since = pane_spawn_epoch_secs.saturating_sub(PANE_CLOCK_SKEW_SECS);
        if let Some(id) = s::most_recent_jsonl_for_cwd_since(home, cwd, since)
            && !claimed.contains(&id)
            && !running.contains(&id)
        {
            let name = s::find_claude_session_name(home, &id);
            return (Some(id), name);
        }
        (None, None)
    })();

    if let (Some(id), _) = &resolved
        && s::is_uuid(id)
        && !s::claude_jsonl_exists(home, cwd, id)
    {
        crate::spyc_debug!(
            "resolve_claude_resume_target: dropping ghost id {} (no JSONL under {})",
            id,
            cwd.display()
        );
        return (None, None);
    }
    resolved
}

#[cfg(test)]
mod claude_resume_tests {
    use super::{claude_fork_command, command_without_resume};

    #[test]
    fn strips_resume_and_session_id() {
        assert_eq!(command_without_resume("claude --resume abc123"), "claude");
        assert_eq!(command_without_resume("claude -r abc123"), "claude");
    }

    #[test]
    fn strips_continue_flags() {
        assert_eq!(command_without_resume("claude --continue"), "claude");
        assert_eq!(command_without_resume("claude -c"), "claude");
    }

    #[test]
    fn bare_resume_does_not_eat_following_flag() {
        // Regression: a bare `--resume`/`-r` (no id) must keep a trailing flag.
        assert_eq!(
            command_without_resume("claude --resume --verbose"),
            "claude --verbose"
        );
        assert_eq!(
            command_without_resume("claude -r --model opus"),
            "claude --model opus"
        );
    }

    #[test]
    fn preserves_unrelated_flags() {
        assert_eq!(
            command_without_resume("claude --model opus --resume abc"),
            "claude --model opus"
        );
    }

    #[test]
    fn bare_resume_at_end_drops_just_the_flag() {
        assert_eq!(command_without_resume("claude --resume"), "claude");
        assert_eq!(command_without_resume("claude -r"), "claude");
    }

    #[test]
    fn empty_input_falls_back_to_claude() {
        assert_eq!(command_without_resume(""), "claude");
        assert_eq!(command_without_resume("  "), "claude");
    }

    /// A TOML `"""…"""` leaves a newline at a command's end, and `^a F`'s
    /// flags belong before it: after it, the shell never reads them.
    #[test]
    fn a_fork_of_a_command_ending_in_blanks_gets_its_flags() {
        for (written, forked) in [
            ("echo -v\n", "echo -v --resume S --fork-session"),
            ("echo -v -c\n", "echo -v --resume S --fork-session"),
            ("echo -v \t\r\n\n", "echo -v --resume S --fork-session"),
            // An escaped blank is its argument's own.
            (r"echo -v\ ", r"echo -v\  --resume S --fork-session"),
        ] {
            let fork = claude_fork_command(written, "S");
            let (shell, args) = crate::shell::pane_invocation(&fork, true);
            let out = std::process::Command::new(shell)
                .args(args)
                .output()
                .unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            assert!(
                said.ends_with(" --resume S --fork-session\n"),
                "{written:?} started with {said:?}"
            );
            assert_eq!(fork, forked, "{written:?}");
        }
        assert_eq!(
            claude_fork_command(" \n", "S"),
            "claude --resume S --fork-session"
        );
    }
}

/// #2009: a claude tab's command, saved and restored, starts as 2.4.0's did,
/// and resumes as it did; only what is inside quotes, and its blanks, come
/// back as written instead of split up.
#[cfg(test)]
mod claude_save_and_restore_tests {
    use crate::state::sessions::{AgentKind, SavedTab};

    const U: &str = "c1a0de00-0000-4000-8000-0000000001a1";
    /// A conversation the save found, by name, so the restore types it
    /// without looking for its transcript.
    const S: &str = "found-by-the-save";

    /// The command a tab written as `written` starts with after a save and a
    /// restore, and the conversation the restore types.
    fn saved_and_restored(written: &str, found: Option<&str>) -> (String, Option<String>) {
        let profile = super::super::profile_for(AgentKind::Claude);
        let tab = SavedTab {
            command: profile.command_without_resume(written),
            label: "c".into(),
            cwd: "/tmp".into(),
            agent_kind: AgentKind::Claude,
            agent_session_id: found.map(String::from),
            agent_session_name: None,
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: String::new(),
            agent_hint: None,
            unopened: false,
        };
        let plan = super::reconstruct_saved_tab(&tab, std::path::Path::new("/tmp"), None);
        let typed = match plan.resume {
            super::super::ResumeAction::ClaudeStdin { session_id } => Some(session_id),
            _ => None,
        };
        (plan.command, typed)
    }

    /// Each way to write claude's resume flags, and quoted arguments beside
    /// them, with the command 2.4.0 started for it; where 2.4.0 broke a quoted
    /// argument, that command with the argument kept whole.
    #[test]
    fn every_spelling_starts_and_resumes_as_in_2_4_0() {
        let rows: Vec<(String, String)> = [
            // Nothing quoted: 2.4.0's own results.
            ("claude -r U", "claude"),
            ("claude -rU", "claude -rU"),
            ("claude --resume U", "claude"),
            ("claude --resume=U", "claude --resume=U"),
            ("claude -c", "claude"),
            ("claude --continue", "claude"),
            ("claude -cr U", "claude -cr U"),
            ("claude -r=U", "claude -r=U"),
            ("claude --verbose -r U", "claude --verbose"),
            ("claude --verbose -rU", "claude --verbose -rU"),
            ("claude --verbose -rNAME", "claude --verbose -rNAME"),
            ("claude --verbose --resume U", "claude --verbose"),
            ("claude --verbose --resume=U", "claude --verbose --resume=U"),
            ("claude --verbose -c", "claude --verbose"),
            ("claude --verbose --continue", "claude --verbose"),
            ("claude --verbose -cr U", "claude --verbose -cr U"),
            ("claude --verbose -r=U", "claude --verbose -r=U"),
            ("claude --verbose -r=NAME", "claude --verbose -r=NAME"),
            // Quoted: as 2.4.0, but for the text inside the quotes.
            (
                r#"claude --allowedTools "Bash(git commit -c *)" -r U"#,
                r#"claude --allowedTools "Bash(git commit -c *)""#,
            ),
            (
                r#"claude --settings '{"permissions":{"deny":["Bash(rm -r *)"]}}' --model opus -c"#,
                r#"claude --settings '{"permissions":{"deny":["Bash(rm -r *)"]}}' --model opus"#,
            ),
            (
                r#"claude --append-system-prompt "-reply in French" --continue"#,
                r#"claude --append-system-prompt "-reply in French""#,
            ),
            (
                r#"claude --add-dir "notes  with blanks" --resume U --verbose"#,
                r#"claude --add-dir "notes  with blanks" --verbose"#,
            ),
            (
                "claude --disallowedTools 'Bash(rm -r *)' -rU",
                "claude --disallowedTools 'Bash(rm -r *)' -rU",
            ),
            (
                r"claude --add-dir notes\ -c\ dir -c",
                r"claude --add-dir notes\ -c\ dir",
            ),
            (r#"claude -r "my  session" --verbose"#, "claude --verbose"),
        ]
        .iter()
        .map(|(written, started)| (written.replace('U', U), started.replace('U', U)))
        .collect();
        let mut wrong = Vec::new();
        for (written, started) in &rows {
            for found in [Some(S), None] {
                let got = saved_and_restored(written, found);
                let want = (started.clone(), found.map(String::from));
                if got != want {
                    wrong.push(format!("{written}, found {found:?}: {got:?}, not {want:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

#[cfg(test)]
mod agy_helpers_tests {
    use super::{agy_conversation_in_command, command_without_agy_resume};

    #[test]
    fn strips_conversation_with_value() {
        assert_eq!(
            command_without_agy_resume("agy --conversation 11111111-1111-1111-1111-111111111111"),
            "agy"
        );
    }

    /// `-c` is agy's alias for `--continue` and takes no value. Reading one
    /// swallowed whatever came next: `agy -c --mode plan` saved as `agy plan`.
    #[test]
    fn c_takes_no_value_so_the_next_argument_survives() {
        assert_eq!(
            command_without_agy_resume("agy -c --mode plan"),
            "agy --mode plan"
        );
        assert_eq!(
            command_without_agy_resume("agy --mode plan -c"),
            "agy --mode plan"
        );
    }

    #[test]
    fn strips_conversation_equals_value() {
        assert_eq!(
            command_without_agy_resume("agy --conversation=11111111-1111-1111-1111-111111111111"),
            "agy"
        );
    }

    #[test]
    fn strips_c_equals_value() {
        assert_eq!(
            command_without_agy_resume("agy -c=true --mode plan"),
            "agy --mode plan"
        );
        assert_eq!(command_without_agy_resume("agy --continue=true"), "agy");
    }

    /// The id a tab spawned on a conversation is pinned to; `--continue`
    /// names none.
    #[test]
    fn agy_conversation_in_command_reads_both_spellings() {
        assert_eq!(
            agy_conversation_in_command("agy -m x --conversation abc --mode plan").as_deref(),
            Some("abc")
        );
        assert_eq!(
            agy_conversation_in_command("agy --conversation=abc").as_deref(),
            Some("abc")
        );
        assert_eq!(agy_conversation_in_command("agy --continue"), None);
        assert_eq!(agy_conversation_in_command("agy --conversation"), None);
        assert_eq!(agy_conversation_in_command("agy"), None);
    }

    #[test]
    fn strips_continue_flag() {
        assert_eq!(command_without_agy_resume("agy --continue"), "agy");
    }

    #[test]
    fn preserves_unrelated_flags() {
        assert_eq!(
            command_without_agy_resume("agy --print \"hello\" --continue"),
            "agy --print \"hello\""
        );
    }

    #[test]
    fn empty_input_falls_back_to_agy() {
        assert_eq!(command_without_agy_resume(""), "agy");
    }
}
