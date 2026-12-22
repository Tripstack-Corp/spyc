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

/// Whether [`fresh_command`] gives `tab`'s agent a prompt or runs it once,
/// as its profile reads it ([`super::AgentProfile::gives_a_prompt`]). A
/// wrapper's words are its own, so it is read knowing no option. The saved
/// command is read too: without its resume, `claude --add-dir a -c fix`
/// leaves the prompt to `--add-dir`.
pub fn fresh_start_gives_a_prompt(tab: &crate::state::sessions::SavedTab) -> bool {
    let gives_a_prompt = |command: &str| {
        if is_wrapper(tab) {
            super::AgentProfile::gives_a_prompt(&super::OtherProfile, command)
        } else {
            super::profile_for(tab.effective_kind()).gives_a_prompt(command)
        }
    };
    gives_a_prompt(&fresh_command(tab)) || gives_a_prompt(&tab.command)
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
/// A resume flag goes ([`claude_resume_flag`]), except one that may be the
/// value of the option before it ([`may_be_text`]), such as
/// `claude --verbose -rNAME`, which stays. The session id after a bare
/// `--resume`/`-r` goes with it, **only** when that word can be an id:
/// `claude --resume --verbose` keeps `--verbose`. The rest of the line stays
/// as written: a flag's look-alike inside a quoted argument
/// (`--allowedTools "Bash(grep -rn:*)"`), and what the shell runs after claude.
pub fn command_without_resume(cmd: &str) -> String {
    let mut out = String::with_capacity(cmd.len());
    let mut copied = 0;
    // Whether the words here are claude's. The first command's are, whatever
    // the program is called; a later one's only once claude is named.
    let mut claudes = true;
    // Whether the word here may be an option's value, or a prompt after `--`.
    let mut operand = false;
    let mut after_dashes = false;
    let mut pieces = shell_pieces(cmd).into_iter().peekable();
    while let Some((piece, span)) = pieces.next() {
        if piece != Piece::Word {
            claudes &= piece == Piece::Redirect;
            // The file a redirection names is none of claude's words.
            pieces.next_if(|(piece, _)| claudes && *piece == Piece::Word);
            continue;
        }
        let raw = &cmd[span.clone()];
        let word = unquoted(raw);
        if !claudes {
            claudes = word.rsplit('/').next() == Some("claude");
            (operand, after_dashes) = (false, false);
            continue;
        }
        let flag = claude_resume_flag(&word).filter(|_| !may_be_text(raw, &word, operand));
        let Some(may_take_id) = flag else {
            after_dashes |= word == "--";
            operand = after_dashes || (word.starts_with('-') && !word.contains('='));
            continue;
        };
        operand = after_dashes;
        let id = pieces.next_if(|(piece, span)| {
            may_take_id && *piece == Piece::Word && !unquoted(&cmd[span.clone()]).starts_with('-')
        });
        out.push_str(cmd[copied..span.start].trim_end());
        copied = id.map_or(span.end, |(_, id)| id.end);
    }
    out.push_str(&cmd[copied..]);
    let stripped = out.trim();
    if stripped.is_empty() {
        "claude".to_string()
    } else {
        stripped.to_string()
    }
}

/// Whether `word` is one of claude's resume flags, and if so whether the word
/// after it may be its session id: `--resume`/`-r` take an optional one,
/// `--continue`/`-c` none, and nor does `--fork-session`, which turns either
/// into a branch (a saved fork resumes its own conversation). A value can be
/// joined on instead, `--resume=ID` or `-rID`, and `-c` run into `-r`.
fn claude_resume_flag(word: &str) -> Option<bool> {
    if let Some(long) = word.strip_prefix("--") {
        let (name, joined) = long
            .split_once('=')
            .map_or((long, false), |(name, _)| (name, true));
        return match name {
            "resume" => Some(!joined),
            "continue" | "fork-session" => Some(false),
            _ => None,
        };
    }
    let short = word.strip_prefix('-')?;
    let after_c = short.trim_start_matches('c');
    if let Some(id) = after_c.strip_prefix('r') {
        return Some(id.is_empty());
    }
    let is_c = after_c.len() < short.len() && (after_c.is_empty() || after_c.starts_with('='));
    is_c.then_some(false)
}

/// Whether `raw`, which reads as the resume flag `word`, may be text that only
/// begins as one: `-reply in French`, `--name -release`. spyc keeps no list of
/// the options that take a value, so any may, and an `operand` (the word after
/// one, or after `--`) goes only when written without quotes and either a flag
/// by itself, a long one, or joined to a session's UUID. `--verbose -rNAME`
/// therefore stays.
fn may_be_text(raw: &str, word: &str, operand: bool) -> bool {
    let quoted = !raw.starts_with('-');
    let joined = !word.starts_with("--") && !matches!(word, "-r" | "-c");
    if !operand {
        return quoted && joined && word.contains(char::is_whitespace);
    }
    let id = word.trim_start_matches(['-', 'c']).trim_start_matches('r');
    let id = id.strip_prefix('=').unwrap_or(id);
    quoted || (joined && !crate::state::sessions::is_uuid(id))
}

/// `raw`, a shell word, as the program reads it: without its quotes. One
/// holding an expansion `shlex` can't read is left as written.
fn unquoted(raw: &str) -> String {
    match shlex::split(raw).as_deref() {
        Some([word]) => word.clone(),
        _ => raw.to_string(),
    }
}

/// What a stretch of a shell command line is, by [`shell_pieces`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// A word, its quotes and expansions included.
    Word,
    /// A redirection's operator, and the descriptor it names.
    Redirect,
    /// What ends a command: `;`, `&&`, `|`, a parenthesis, a newline.
    Separator,
}

/// `cmd`'s words and operators, in order, by their bytes in it. Every split is
/// at an ASCII byte, so each range is a slice of `cmd`.
fn shell_pieces(cmd: &str) -> Vec<(Piece, std::ops::Range<usize>)> {
    let bytes = cmd.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let start = i;
        if is_shell_operator(b) {
            let run = bytes[i..].iter().take_while(|b| is_shell_operator(**b));
            i += run.count();
            let piece = if cmd[start..i].contains(['<', '>']) {
                Piece::Redirect
            } else {
                Piece::Separator
            };
            out.push((piece, start..i));
        } else if b.is_ascii_whitespace() {
            i += 1;
        } else {
            i = shell_word_end(bytes, i);
            let descriptor = matches!(bytes.get(i), Some(b'<' | b'>'))
                && bytes[start..i].iter().all(u8::is_ascii_digit);
            let piece = if descriptor {
                Piece::Redirect
            } else {
                Piece::Word
            };
            out.push((piece, start..i));
        }
    }
    out
}

const fn is_shell_operator(b: u8) -> bool {
    matches!(b, b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')' | b'\n')
}

/// Where the shell word starting at `i` ends: at the first blank or operator
/// outside quotes, an escape and a command substitution.
fn shell_word_end(bytes: &[u8], mut i: usize) -> usize {
    let mut quote = None;
    while let Some(&b) = bytes.get(i) {
        match b {
            _ if quote == Some(b) => quote = None,
            _ if quote == Some(b'\'') => {}
            b'\\' => i += 1,
            b'`' => i = matching(bytes, i + 1, None, b'`'),
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = matching(bytes, i + 2, Some(b'('), b')');
            }
            b'\'' | b'"' if quote.is_none() => quote = Some(b),
            _ if quote.is_none() && (b.is_ascii_whitespace() || is_shell_operator(b)) => break,
            _ => {}
        }
        i += 1;
    }
    i.min(bytes.len())
}

/// Where the `close` is that ends what was opened just before `i`, past any
/// pair nested in it; the end of `bytes` when nothing closes it.
fn matching(bytes: &[u8], i: usize, open: Option<u8>, close: u8) -> usize {
    let mut depth = 1_usize;
    let at = bytes.iter().skip(i).position(|b| {
        if *b == close {
            depth -= 1;
        } else if Some(*b) == open {
            depth += 1;
        }
        depth == 0
    });
    at.map_or(bytes.len(), |at| i + at)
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
    format!(
        "{} --resume {sid} --fork-session",
        command_without_resume(cmd)
    )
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
    use super::command_without_resume;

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

    /// #2009: a value can be joined to its flag, and `-c` and `-r` to each
    /// other.
    #[test]
    fn strips_every_spelling_of_resume_and_continue() {
        let kept: Vec<String> = [
            "--resume=abc",
            "--resume='my session'",
            "--resume=\"$(cat last id)\"",
            "--resume=$(cat $(last) id)",
            "--resume=`cat last id`",
            "--resume 'my session'",
            "'--resume=abc'",
            "-r=abc",
            "-rabc",
            "-r'my session'",
            "-cr abc",
            "-crabc",
            "--continue=x",
            "-c=x",
            "--fork-session=true",
            "--resume=abc --fork-session",
        ]
        .iter()
        .map(|flags| format!("claude --model opus {flags} --verbose"))
        .filter(|cmd| command_without_resume(cmd) != "claude --model opus --verbose")
        .map(|cmd| format!("{cmd} => {}", command_without_resume(&cmd)))
        .collect();
        assert!(kept.is_empty(), "{kept:#?}");
        assert_eq!(command_without_resume("claude --resume="), "claude");
        assert_eq!(
            command_without_resume("FOO='a  b' claude -rabc"),
            "FOO='a  b' claude"
        );
    }

    /// What only looks like a resume flag stays: inside another argument's
    /// quotes, in another program's arguments, or in another option.
    #[test]
    fn a_resume_flags_look_alikes_stay_as_written() {
        let changed: Vec<String> = [
            "claude --allowedTools \"Bash(grep -rn:*)  Bash(git commit -c *)\"",
            "claude --disallowedTools 'Bash(rm -rf *)' --verbose",
            "claude 'what does --resume=abc do'",
            "claude \"$(grep -rn -c todo .)\"",
            "claude \"$(printf \"x -c y\")\"",
            "claude --resume-later --continued -d=c -",
            "claude --verbose; grep -rn todo -c",
            "claude\\ -r",
            "claude \\",
            "claude --verbose\ngrep -rn todo -c",
        ]
        .iter()
        .filter(|cmd| command_without_resume(cmd) != **cmd)
        .map(|cmd| format!("{cmd} => {}", command_without_resume(cmd)))
        .collect();
        assert!(changed.is_empty(), "{changed:#?}");
    }

    /// An option's value, or a prompt, that begins as a resume flag does is
    /// text: `-reply in French` is no `-r` with `eply in French` for its id.
    #[test]
    fn text_that_begins_as_a_resume_flag_stays_as_written() {
        let changed: Vec<String> = [
            r#"claude --append-system-prompt "-reply in French" --permission-mode plan"#,
            "claude --append-system-prompt '-crisp answers' --permission-mode plan",
            r"claude --append-system-prompt \-reply\ in\ French --permission-mode plan",
            r#"claude --append-system-prompt "--resume=x names a session" --verbose"#,
            r#"claude --append-system-prompt "--continue" --verbose"#,
            "claude --name -release --permission-mode plan",
            "claude --name 2>err.log -release",
            r#"claude --model opus "-reply in French, please""#,
            r#"claude "-r is a flag, what does it do?""#,
            r#"claude -- "-r what""#,
            "claude -- say -release",
        ]
        .iter()
        .filter(|cmd| command_without_resume(cmd) != **cmd)
        .map(|cmd| format!("{cmd} => {}", command_without_resume(cmd)))
        .collect();
        assert!(changed.is_empty(), "{changed:#?}");
    }

    /// Next to an option that may take a value, a flag still goes when it can
    /// be nothing else.
    #[test]
    fn a_plain_resume_flag_goes_wherever_it_stands() {
        let id = "c1a0de00-0000-4000-8000-0000000001a1";
        for flags in [
            "-r",
            "-c",
            "--continue",
            "--resume abc",
            "--resume=abc",
            "--resume='my session'",
            &format!("-r{id}"),
            &format!("-r={id}"),
            &format!("-cr{id}"),
            "--fork-session -rabc",
        ] {
            let cmd = format!("claude --verbose {flags} --ide");
            assert_eq!(
                command_without_resume(&cmd),
                "claude --verbose --ide",
                "{cmd}"
            );
        }
        for (cmd, stripped) in [
            ("claude --model=opus -rabc", "claude --model=opus"),
            ("claude '-rabc' --verbose", "claude --verbose"),
            ("claude '--resume=my session' --verbose", "claude --verbose"),
            ("claude -- hi; claude -rabc", "claude -- hi; claude"),
        ] {
            assert_eq!(command_without_resume(cmd), stripped);
        }
    }

    /// Only a bare `--resume` or `-r` takes the word after it: a prompt after any
    /// other spelling stays.
    #[test]
    fn a_prompt_after_a_flag_that_takes_no_id_stays() {
        for cmd in [
            "claude -c hi",
            "claude --continue hi",
            "claude -rabc hi",
            "claude --resume=abc hi",
        ] {
            assert_eq!(command_without_resume(cmd), "claude hi", "{cmd}");
        }
    }

    /// A backslash is plain text in single quotes, and an escape in double ones.
    #[test]
    fn a_backslash_in_quotes_reads_as_the_shell_reads_it() {
        assert_eq!(
            command_without_resume(r"claude --add-dir 'a\' -c --verbose"),
            r"claude --add-dir 'a\' --verbose"
        );
        let escaped = r#"claude --append-system-prompt "say \"hi\" -c now" --verbose"#;
        assert_eq!(command_without_resume(escaped), escaped);
    }

    /// The flag goes and the shell's own syntax around it stays.
    #[test]
    fn stripping_leaves_the_rest_of_the_shell_line() {
        for (cmd, stripped) in [
            ("claude --resume=abc; exec zsh", "claude; exec zsh"),
            ("claude --resume && exec zsh", "claude && exec zsh"),
            ("claude --resume 2>err.log", "claude 2>err.log"),
            ("claude 2>&1 --resume=abc", "claude 2>&1"),
            ("claude -c || claude", "claude || claude"),
            (
                "claude --resume=abc || exec /opt/bin/claude -c --verbose",
                "claude || exec /opt/bin/claude --verbose",
            ),
        ] {
            assert_eq!(command_without_resume(cmd), stripped, "{cmd}");
        }
    }

    /// #2009, a row a spelling: what is a resume goes wherever it stands,
    /// and a value or a prompt that only looks like one stays.
    #[test]
    fn a_resume_goes_in_every_spelling_and_a_value_stays() {
        let wrong: Vec<String> = [
            // After an option that takes no value.
            ("claude --verbose -rNAME", "claude --verbose"),
            ("claude --verbose -crNAME --ide", "claude --verbose --ide"),
            (r#"claude --verbose "--resume=NAME""#, "claude --verbose"),
            ("claude --debug -rNAME", "claude --debug"),
            // The word after an option that needs a value is its value.
            (
                "claude --append-system-prompt -r --verbose",
                "claude --append-system-prompt -r --verbose",
            ),
            ("claude --name -rabc", "claude --name -rabc"),
            ("claude --name --continue", "claude --name --continue"),
            ("claude --model opus -rNAME", "claude --model opus"),
            // `$'…'` reads an escaped quote as part of the word.
            (
                r"claude $'it\'s -r x' --verbose",
                r"claude $'it\'s -r x' --verbose",
            ),
            // A line that goes on after a backslash.
            (
                "claude \\\n  --resume abc \\\n  --verbose",
                "claude \\\n  --verbose",
            ),
            ("claude --verbose \\\n  -r abc", "claude --verbose"),
            // An option that takes every word up to the next one would take
            // the prompt the resume flag kept from it.
            (
                r#"claude --add-dir a -c "fix it""#,
                r#"claude --add-dir=a "fix it""#,
            ),
            (
                r#"claude --add-dir a b --resume=x "fix it""#,
                r#"claude --add-dir a --add-dir=b "fix it""#,
            ),
            ("claude --add-dir a -c --ide", "claude --add-dir a --ide"),
            ("claude --add-dir a -c", "claude --add-dir a"),
            // The other ways to name a conversation.
            ("claude --from-pr 12 --ide", "claude --ide"),
            ("claude --from-pr=12", "claude"),
            ("claude --from-pr --ide", "claude --ide"),
            ("claude --teleport abc", "claude"),
            ("claude --teleport", "claude"),
            (
                "claude --session-id c1a0de00-0000-4000-8000-0000000001a1 --ide",
                "claude --ide",
            ),
            (
                "claude --session-id=c1a0de00-0000-4000-8000-0000000001a1",
                "claude",
            ),
            // A cloud session is a job of its own, not a resume.
            ("claude --cloud 'fix it'", "claude --cloud 'fix it'"),
        ]
        .iter()
        .filter(|(cmd, want)| command_without_resume(cmd) != *want)
        .map(|(cmd, _)| format!("{cmd} => {}", command_without_resume(cmd)))
        .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn empty_input_falls_back_to_claude() {
        assert_eq!(command_without_resume(""), "claude");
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

    /// #2009: agy's line is read as the shell reads it, so an argument keeps
    /// its blanks and a flag's look-alike in one stays.
    #[test]
    fn an_argument_with_blanks_stays_as_written() {
        let wrong: Vec<String> = [
            ("agy \"what does -c  do\"", "agy \"what does -c  do\""),
            ("agy -m 'a  b' -c", "agy -m 'a  b'"),
            ("agy --conversation 'a b' --mode plan", "agy --mode plan"),
            ("agy '--conversation=a b' --mode plan", "agy --mode plan"),
            ("agy --mode plan \\\n  -c", "agy --mode plan"),
            ("agy --model -c", "agy --model -c"),
        ]
        .iter()
        .filter(|(cmd, want)| command_without_agy_resume(cmd) != *want)
        .map(|(cmd, _)| format!("{cmd} => {}", command_without_agy_resume(cmd)))
        .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(
            agy_conversation_in_command("agy --conversation 'a b'").as_deref(),
            Some("a b")
        );
        assert_eq!(
            agy_conversation_in_command("agy \"say --conversation abc\""),
            None
        );
    }

    #[test]
    fn empty_input_falls_back_to_agy() {
        assert_eq!(command_without_agy_resume(""), "agy");
    }
}
