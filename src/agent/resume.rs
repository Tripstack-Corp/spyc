//! Pure resume-flag parsing for the agent profiles.
//!
//! These helpers strip a CLI's resume/continue flags from a saved command
//! line (so session restore can re-derive a clean baseline) and parse
//! `agy --list-sessions` output. They are pure decisions with no
//! `App` or OS dependency — they live here, next to the `AgentProfile` impls
//! that call them, rather than in `crate::app` (MVU Stage 4: the agent layer
//! shouldn't reach back up into `app` for its own behaviour).

use super::codex_command::Takes;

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

/// Whether restoring `tab` by `plan` would send its agent a prompt it had
/// when it first ran (#2478): [`fresh_start_gives_a_prompt`], and the plan
/// resumes no conversation spyc knows to be the tab's. Zot's `--continue`,
/// the newest in its directory, is none. A wrapper is relaunched as written
/// (#610).
pub fn sends_its_prompt_again(
    tab: &crate::state::sessions::SavedTab,
    plan: &super::RestorePlan,
) -> bool {
    let known = match plan.resume {
        super::ResumeAction::ClaudeStdin { .. } => true,
        super::ResumeAction::Refuse { .. } => return false,
        super::ResumeAction::None => {
            tab.agent_session_id.is_some() && plan.command != fresh_command(tab)
        }
    };
    !known && tab.is_an_agents() && !is_wrapper(tab) && fresh_start_gives_a_prompt(tab)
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

/// Strip claude's resume flags from a command line. Used to derive a
/// fresh-session fallback when an automatic resume fails — we want to preserve
/// any other flags the user had on their original `claude` invocation but drop
/// the resume itself so the fallback doesn't fail for the same reason.
/// `--session-id` goes too: claude starts no second session under an id it
/// has used.
pub fn command_without_resume(cmd: &str) -> String {
    without_resume(cmd, &CLAUDE)
}

/// How an agent's command line names the conversation it resumes, for
/// [`without_resume`].
struct Selectors {
    /// The program's name, by which a later command of the line is told, and
    /// what an empty line starts.
    program: &'static str,
    /// Whether a word names a conversation, and whether the next is its id.
    selector: fn(&str) -> Option<Id>,
    /// What its other options take. One it doesn't know may take a value or
    /// none.
    option: fn(&str) -> Option<Takes>,
}

/// Whether the word after a resume flag is its conversation's id.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Id {
    /// Never: it is joined to the flag, or the flag takes none.
    Joined,
    /// When it isn't an option.
    Optional,
    /// Always.
    Required,
}

static CLAUDE: Selectors = Selectors {
    program: "claude",
    selector: claude_selector,
    option: super::claude_profile::option,
};

static AGY: Selectors = Selectors {
    program: "agy",
    selector: |word| match super::codex_command::option_parts(word) {
        ("--conversation", false) => Some(Id::Required),
        ("--conversation" | "--continue", _) | ("-c", false) => Some(Id::Joined),
        ("-c", true) if word.starts_with("-c=") => Some(Id::Joined),
        _ => None,
    },
    option: super::agy_option,
};

static ZOT: Selectors = Selectors {
    program: "zot",
    selector: |word| match super::codex_command::option_parts(word) {
        ("--session", false) => Some(Id::Required),
        ("--session" | "--continue" | "--resume", _) | ("-c" | "-r", false) => Some(Id::Joined),
        ("-c" | "-r", true) if word[2..].starts_with('=') => Some(Id::Joined),
        _ => None,
    },
    option: super::zot_option,
};

/// A resume flag of a command line, and what of the line goes with it.
struct Selection {
    /// From the end of the word before the flag to the end of its id.
    span: std::ops::Range<usize>,
    /// The flag as the program reads it, with any id joined to it.
    word: String,
    /// The id in a word of its own.
    id: Option<String>,
}

/// `cmd` without the flags by which `agent` resumes a conversation. The rest
/// of the line stays as written: a flag's look-alike inside a quoted argument
/// (`--allowedTools "Bash(grep -rn:*)"`), and what the shell runs after the
/// agent. Only what the flag kept from an option that takes several words
/// needs one change: `--add-dir a -c "fix it"` becomes `--add-dir=a "fix it"`,
/// since `--add-dir a "fix it"` would read the prompt as a directory.
fn without_resume(cmd: &str, agent: &Selectors) -> String {
    let (selections, joins) = selections(cmd, agent);
    let mut edits = joins;
    edits.extend(selections.into_iter().map(|s| (s.span, String::new())));
    edits.sort_by_key(|(span, _)| span.start);
    let mut out = String::with_capacity(cmd.len());
    let mut copied = 0;
    for (span, new) in edits {
        out.push_str(&cmd[copied..span.start]);
        out.push_str(&new);
        copied = span.end;
    }
    // Up to the last word: a blank it escapes is its own.
    let end = shell_pieces(cmd)
        .iter()
        .rfind(|(_, span)| !cmd[span.clone()].trim().is_empty())
        .map_or(copied, |(_, span)| span.end.max(copied));
    out.push_str(&cmd[copied..end]);
    let stripped = out.trim_start();
    if stripped.is_empty() {
        agent.program.to_string()
    } else {
        stripped.to_string()
    }
}

/// What the word after an option may be.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// A word of its own: the option before it has all it takes.
    Own,
    /// The value of an option spyc doesn't know, or a word of its own.
    Either,
    /// The option's value, whatever it looks like.
    Value,
}

/// An option that takes every word up to the next option, as it is read.
struct Values {
    name: String,
    /// Where the option ends.
    end: usize,
    /// Its last value, and whether it is the only one.
    last: Option<(std::ops::Range<usize>, bool)>,
    /// Whether a resume flag has ended it since.
    ended: bool,
}

/// The resume flags of `agent` in `cmd`, and what to write in place of what
/// so that an option they ended still ends there without them.
fn selections(cmd: &str, agent: &Selectors) -> (Vec<Selection>, Vec<Edit>) {
    let (mut found, mut joins) = (Vec::new(), Vec::new());
    // Whether the words here are the agent's. The first command's are, whatever
    // the program is called; a later one's only once the agent is named.
    let mut ours = true;
    let (mut next, mut after_dashes) = (Next::Own, false);
    let mut values: Option<Values> = None;
    let mut end = 0;
    let mut pieces = shell_pieces(cmd).into_iter().peekable();
    while let Some((piece, span)) = pieces.next() {
        let from = std::mem::replace(&mut end, span.end);
        if piece != Piece::Word {
            ours &= piece == Piece::Redirect;
            // The file a redirection names is none of the agent's words.
            if let Some((_, file)) = pieces.next_if(|(piece, _)| ours && *piece == Piece::Word) {
                end = file.end;
            }
            continue;
        }
        let raw = &cmd[span.clone()];
        let word = unquoted(raw);
        if !ours {
            ours = word.rsplit('/').next() == Some(agent.program);
            (next, after_dashes, values) = (Next::Own, false, None);
            continue;
        }
        let selector = (agent.selector)(&word)
            .filter(|_| next != Next::Value && !may_be_text(raw, &word, next == Next::Either));
        if let Some(takes) = selector {
            let id = pieces.next_if(|(piece, span)| {
                *piece == Piece::Word
                    && match takes {
                        Id::Joined => false,
                        Id::Optional => !unquoted(&cmd[span.clone()]).starts_with('-'),
                        Id::Required => true,
                    }
            });
            let id = id.map(|(_, span)| {
                end = span.end;
                unquoted(&cmd[span])
            });
            if let Some(values) = &mut values {
                values.ended = true;
            }
            next = Next::Own;
            found.push(Selection {
                span: from..end,
                word,
                id,
            });
            continue;
        }
        if next == Next::Value || !word.starts_with('-') {
            if let Some(open) = values.take() {
                if open.ended {
                    joins.extend(joined_to_its_option(cmd, &open));
                } else {
                    let only = open.last.is_none();
                    let last = Some((span, only));
                    values = Some(Values { last, ..open });
                }
            }
            next = if after_dashes { Next::Value } else { Next::Own };
            continue;
        }
        values = None;
        after_dashes = word == "--";
        let (name, attached) = super::codex_command::option_parts(&word);
        let takes = (agent.option)(name).filter(|_| !attached);
        next = match takes {
            _ if after_dashes => Next::Value,
            Some(Takes::Value | Takes::Values) => Next::Value,
            None if !attached => Next::Either,
            _ => Next::Own,
        };
        if takes == Some(Takes::Values) {
            values = Some(Values {
                name: name.to_owned(),
                end: span.end,
                last: None,
                ended: false,
            });
        }
    }
    (found, joins)
}

/// What to write in place of a stretch of a command line.
type Edit = (std::ops::Range<usize>, String);

/// The last value of `values` joined to its option, so no word after it is one:
/// `--add-dir=a`. Not for a value the shell makes several words of, or finds a
/// home in, which it wouldn't there.
fn joined_to_its_option(cmd: &str, values: &Values) -> Option<Edit> {
    let (last, only) = values.last.as_ref()?;
    if cmd[last.clone()].starts_with('~') || cmd[last.clone()].contains(['*', '?', '[', '{']) {
        return None;
    }
    Some(if *only {
        (values.end..last.start, "=".to_owned())
    } else {
        (last.start..last.start, format!("{}=", values.name))
    })
}

/// Whether `word` is one of claude's resume flags: `--resume`/`-r`, `--from-pr`
/// and `--teleport` take an optional id, `--session-id` needs one,
/// `--continue`/`-c` takes none, and nor does `--fork-session`, which turns a
/// resume into a branch (a saved fork resumes its own conversation). A value
/// can be joined on instead, `--resume=ID` or `-rID`, and `-c` run into `-r`.
fn claude_selector(word: &str) -> Option<Id> {
    if word.starts_with("--") {
        return match super::codex_command::option_parts(word) {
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

/// Whether `raw`, which reads as the resume flag `word`, may be text that only
/// begins as one: `-reply in French`. An option spyc doesn't know may take a
/// value, so an `operand`, the word after one, goes only when written without
/// quotes and either a flag by itself, a long one, or joined to a session's
/// UUID.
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
        } else if b == b'\\' && bytes.get(i + 1) == Some(&b'\n') {
            // The line goes on.
            i += 2;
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
            // `$'…'`, where a backslash escapes a quote.
            b'$' if quote.is_none() && bytes.get(i + 1) == Some(&b'\'') => {
                i += 2;
                while bytes.get(i).is_some_and(|b| *b != b'\'') {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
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
    selections(cmd, &AGY).0.into_iter().find_map(|selection| {
        let joined = selection.word.strip_prefix("--conversation=");
        joined.map(str::to_owned).or(selection.id)
    })
}

/// Strip Antigravity's resume selectors from a command line: `--conversation
/// <UUID>` and `--continue`, whose alias `-c` takes no value, so the argument
/// after it stays. Each also has its `--flag=value` spelling.
pub fn command_without_agy_resume(cmd: &str) -> String {
    without_resume(cmd, &AGY)
}

/// Strip zot's resume flags so a saved baseline restores cleanly:
/// `-c`/`--continue` and `-r`/`--resume` (no-arg) plus `--session <path>` /
/// `--session=<path>` (a specific session file). Restore re-decorates with
/// `--continue`.
pub fn command_without_zot_resume(cmd: &str) -> String {
    without_resume(cmd, &ZOT)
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

    /// The prompt a resume flag kept from the option before it stays the prompt
    /// once the flag has gone: a last value the shell leaves as one word is
    /// joined to its option, any other option goes after the prompt.
    #[test]
    fn a_prompt_a_resume_kept_from_an_option_stays_the_prompt() {
        stripped_to(&[
            (
                r#"claude --allowedTools "Bash(git *)" -c "fix it""#,
                r#"claude --allowedTools="Bash(git *)" "fix it""#,
            ),
            (
                r#"claude --allowedTools a Bash\(git\ \*\) -c "fix it""#,
                r#"claude --allowedTools a --allowedTools=Bash\(git\ \*\) "fix it""#,
            ),
            (
                r#"claude --add-dir ~/a -c "fix it""#,
                r#"claude "fix it" --add-dir ~/a"#,
            ),
            (
                r#"claude --add-dir ~/a b* -c "fix it" --verbose"#,
                r#"claude "fix it" --add-dir ~/a b* --verbose"#,
            ),
            (
                r#"claude --add-dir $DIRS -r ID "fix it""#,
                r#"claude "fix it" --add-dir $DIRS"#,
            ),
            (r#"claude -d -c "fix it""#, r#"claude "fix it" -d"#),
            (r#"claude --debug -c "fix it""#, r#"claude "fix it" --debug"#),
            (
                r#"claude -w -r ID "fix it" --model opus"#,
                r#"claude "fix it" -w --model opus"#,
            ),
            (
                "claude --worktree -c fix -r ID it 2>err.log; exec zsh",
                "claude fix it --worktree 2>err.log; exec zsh",
            ),
            ("claude --debug -c -- hi", "claude --debug -- hi"),
            // One that has its value, or that nothing follows, stays.
            ("claude --debug api -c hi", "claude --debug api hi"),
            ("claude --debug -c --ide", "claude --debug --ide"),
            ("claude --worktree=a -c hi", "claude --worktree=a hi"),
        ]);
    }

    /// `-p` and `-c` or `-r` in one word: only the resume goes.
    #[test]
    fn a_resume_typed_in_one_word_with_print_goes_alone() {
        stripped_to(&[
            ("claude -cp hi", "claude -p hi"),
            ("claude -pc hi", "claude -p hi"),
            ("claude '-pc' hi", "claude -p hi"),
            ("claude -pr ID hi", "claude -p hi"),
            ("claude -cprID hi", "claude -p hi"),
            ("claude -p hi", "claude -p hi"),
            ("claude --name -cp hi", "claude --name -cp hi"),
        ]);
    }

    /// A subcommand's options are its own.
    #[test]
    fn a_subcommands_options_stay() {
        stripped_to(&[
            ("claude mcp serve -c", "claude mcp serve -c"),
            (
                "X=1 /bin/claude --verbose mcp add x -- claude -c",
                "X=1 /bin/claude --verbose mcp add x -- claude -c",
            ),
            (
                "claude mcp serve -c; claude -c",
                "claude mcp serve -c; claude",
            ),
            ("claude -c mcp list -r", "claude mcp list -r"),
            ("claude 'mcp serve' -c", "claude 'mcp serve'"),
            ("claude --name mcp -c", "claude --name mcp"),
        ]);
    }

    /// Where a flag may be another option's value, the line stays as written.
    #[test]
    fn a_line_spyc_cant_tell_the_resume_of_stays_as_written() {
        let lines = [
            r#"claude --unknown -c "fix it""#,
            "claude --unknown -r ID -c fix",
            "claude --unknown -rfoo --verbose",
            "claude --unknown -cp hi",
            "claude -cd api",
        ];
        stripped_to(&lines.map(|line| (line, line)));
    }

    /// `--name -r` names the session `-r`: the word after it is the prompt.
    #[test]
    fn a_value_that_looks_like_an_option_is_still_a_value() {
        let gives = |line| {
            crate::agent::AgentProfile::gives_a_prompt(
                &crate::agent::claude_profile::ClaudeProfile,
                line,
            )
        };
        assert!(gives(r#"claude --name -r "fix it""#));
        assert!(!gives("claude --name -r --verbose"));
        assert!(!gives("claude --name -p"));
        assert!(!gives("claude --add-dir -a b"));
    }

    /// Each line without its resume, by a row of `(line, what is left)`.
    fn stripped_to(rows: &[(&str, &str)]) {
        let wrong: Vec<String> = rows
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
