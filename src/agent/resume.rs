//! Pure resume-flag parsing for the agent profiles.
//!
//! These helpers strip a CLI's resume/continue flags from a saved command
//! line (so session restore can re-derive a clean baseline) and parse
//! `agy --list-sessions` output. They are pure decisions with no
//! `App` or OS dependency — they live here, next to the `AgentProfile` impls
//! that call them, rather than in `crate::app` (the agent layer shouldn't
//! reach back up into `app` for its own behaviour).

use super::options::{AGY, Agent, Bundle, CLAUDE, FRESH_ZOT, Id, Takes, ZOT};

/// Whether `tab`'s command is a wrapper around its agent (#610): its
/// `[[pane.tab]] agent` hint names an agent the command itself isn't.
pub(super) fn is_wrapper(tab: &crate::state::sessions::SavedTab) -> bool {
    tab.agent_hint
        .is_some_and(|kind| super::detect(&tab.command).kind() != kind)
}

/// `tab`'s command as a restore that starts it fresh spawns it: without any
/// resume an older save kept in it, or the name of a session zot would go on
/// in. A wrapper's is relaunched as written.
pub fn fresh_command(tab: &crate::state::sessions::SavedTab) -> String {
    if is_wrapper(tab) {
        tab.command.clone()
    } else if tab.effective_kind() == crate::state::sessions::AgentKind::Zot {
        without_resume(&tab.command, &FRESH_ZOT)
    } else {
        super::profile_for(tab.effective_kind()).command_without_resume(&tab.command)
    }
}

/// What a command line gives its agent to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Gives {
    /// Nothing: the agent waits for its user, or runs a command of its own.
    Nothing,
    /// A prompt, every word of it known.
    Prompt,
    /// Something no word of it can be taken out for: a job (`-p`, `--cloud`),
    /// or a prompt the shell feeds it.
    Job,
    /// A word that may be a prompt or an option's value, or one the shell may
    /// make several of.
    Unknown,
}

fn gives(cmd: &str, agent: &Agent) -> Gives {
    let line = Line::read(cmd, agent);
    let unnamed = line.given.is_none() && shell_pieces(cmd).len() > 1;
    if line.unclear || unnamed {
        Gives::Unknown
    } else {
        line.gives
    }
}

/// Whether `cmd` gives `agent` a prompt or a job, or spyc can't tell.
pub(super) fn gives_a_prompt(cmd: &str, agent: &Agent) -> bool {
    gives(cmd, agent) != Gives::Nothing
}

/// Whether `tab`'s command only may give its agent a prompt: spyc can't tell.
pub fn prompt_is_unknown(tab: &crate::state::sessions::SavedTab) -> bool {
    selectors_of(tab).is_some_and(|agent| gives(&tab.command, agent) == Gives::Unknown)
}

/// Whether [`fresh_command`] gives `tab`'s agent a prompt or runs it once,
/// as its profile reads it ([`super::AgentProfile::gives_a_prompt`]). A
/// wrapper's words are its own, so it is read knowing no option. The saved
/// command is read too: without its resume, `claude --add-dir a -c fix`
/// leaves the prompt to `--add-dir`. So does a line whose resume spyc can't
/// tell ([`resume_is_unclear`]), which a fresh start would keep.
pub fn fresh_start_gives_a_prompt(tab: &crate::state::sessions::SavedTab) -> bool {
    let gives_a_prompt = |command: &str| {
        if is_wrapper(tab) {
            super::AgentProfile::gives_a_prompt(&super::OtherProfile, command)
        } else {
            super::profile_for(tab.effective_kind()).gives_a_prompt(command)
        }
    };
    resume_is_unclear(tab) || gives_a_prompt(&fresh_command(tab)) || gives_a_prompt(&tab.command)
}

/// Whether `command` by itself gives an agent it starts a prompt or runs it
/// once, or spyc can't tell: no hint and no conversation is asked about.
pub fn command_gives_a_prompt(command: &str) -> bool {
    let agent = super::detect(command);
    if agent.kind() == crate::state::sessions::AgentKind::Other {
        super::behind_a_shell::gives_an_agent_a_prompt(command)
    } else {
        agent.gives_a_prompt(command)
    }
}

/// Whether `tab`'s command has what may be a resume flag or another option's
/// value, so spyc leaves it as written: a start by it may go on in some other
/// conversation.
pub fn resume_is_unclear(tab: &crate::state::sessions::SavedTab) -> bool {
    !is_wrapper(tab)
        && selectors_of(tab).is_some_and(|agent| Line::read(&tab.command, agent).unclear)
}

/// Whether `tab`'s fresh start may still go to a session of its agent's that
/// runs already: its command is for one (`claude attach ID`), or spyc can't
/// tell the option that names one.
pub fn goes_to_a_session(tab: &crate::state::sessions::SavedTab) -> bool {
    !is_wrapper(tab)
        && selectors_of(tab).is_some_and(|agent| {
            let zot = agent.program == ZOT.program;
            let line = Line::read(&tab.command, if zot { &FRESH_ZOT } else { agent });
            line.to_a_session || line.unclear
        })
}

/// How `tab`'s agent names the conversation it resumes, for one whose line
/// [`Line`] reads.
fn selectors_of(tab: &crate::state::sessions::SavedTab) -> Option<&'static Agent> {
    use crate::state::sessions::AgentKind;
    match tab.effective_kind() {
        AgentKind::Claude => Some(&CLAUDE),
        AgentKind::Agy => Some(&AGY),
        AgentKind::Zot => Some(&ZOT),
        _ => None,
    }
}

/// Whether zot, started by `cmd`, keeps a conversation that `cmd` doesn't
/// name: neither a session of its own, nor one of its commands, nor
/// `--no-session`.
pub fn zot_session_is_unknown(cmd: &str) -> bool {
    let line = Line::read(cmd, &FRESH_ZOT);
    let kept = !has_word(cmd, "--no-session");
    kept && !line.unclear && !line.to_a_session && !line.to_a_command && line.found.is_empty()
}

/// Whether `word` is one of `cmd`'s, however it is quoted.
pub fn has_word(cmd: &str, word: &str) -> bool {
    (shell_pieces(cmd).into_iter()).any(|(_, span)| unquoted(&cmd[span]) == word)
}

/// Whether `plan` goes back to the conversation spyc knows to be `tab`'s.
pub fn resumes_its_own(tab: &crate::state::sessions::SavedTab, plan: &super::RestorePlan) -> bool {
    match plan.resume {
        super::ResumeAction::ClaudeStdin { .. } => true,
        super::ResumeAction::Refuse { .. } | super::ResumeAction::Unlearned => false,
        super::ResumeAction::None => {
            tab.agent_session_id.is_some() && plan.command != fresh_command(tab)
        }
    }
}

/// Whether restoring `tab` by `plan` would send its agent a prompt it had
/// when it first ran (#2478): [`fresh_start_gives_a_prompt`], unless the plan
/// goes back to the tab's own conversation without its prompt
/// ([`reconstruct_saved_tab`]). A wrapper is relaunched as written (#610),
/// unless its own words start an agent with a prompt ([`super::behind_a_shell`],
/// #2787), which no resume leaves out of them.
pub fn sends_its_prompt_again(
    tab: &crate::state::sessions::SavedTab,
    plan: &super::RestorePlan,
) -> bool {
    if matches!(plan.resume, super::ResumeAction::Refuse { .. }) {
        return false;
    }
    let resumed_only = resumes_its_own(tab, plan)
        && selectors_of(tab).is_none_or(|agent| without_prompt(&tab.command, agent).is_some());
    if super::detect(&tab.command).kind() == crate::state::sessions::AgentKind::Other
        && super::behind_a_shell::gives_an_agent_a_prompt(&tab.command)
    {
        return true;
    }
    !resumed_only && tab.is_an_agents() && !is_wrapper(tab) && fresh_start_gives_a_prompt(tab)
}

/// Modern saves with an unresolved Codex home cannot adopt a new launch home.
/// Legacy saves retain their inherited-home compatibility. A claude tab's
/// conversation is looked for in the home it was saved with, else in
/// `claude_home`, spyc's own. A plan that goes back to the tab's own
/// conversation gives no prompt: the conversation has it already. One spyc
/// can't tell in the command stays ([`sends_its_prompt_again`]).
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
    let rebuilt = |command: &str| {
        super::profile_for(tab.effective_kind()).reconstruct_restore(
            command,
            tab.agent_session_id.as_deref(),
            cwd,
            claude_home,
        )
    };
    let plan = rebuilt(&tab.command);
    if !resumes_its_own(tab, &plan) {
        return plan;
    }
    selectors_of(tab)
        .and_then(|agent| without_prompt(&tab.command, agent))
        .map_or(plan, |command| rebuilt(&command))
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
/// agent. Only what the flag kept from an option before it needs a change
/// ([`Line::keep_from`]), since `--add-dir a "fix it"` would read the prompt
/// as a directory. A line [`Line::unclear`] stays whole.
fn without_resume(cmd: &str, agent: &Agent) -> String {
    let line = Line::read(cmd, agent);
    let mut edits = line.edits;
    if line.unclear {
        edits.clear();
    } else {
        edits.extend(line.found.into_iter().map(|s| (s.span, String::new())));
    }
    edited(cmd, edits, agent)
}

/// `cmd` without the prompt it gives `agent`, its resume flags left in it.
/// `None` when it gives one no word of it is, as `-p` and a pipe do, or when
/// spyc can't tell ([`Gives`]).
pub(super) fn without_prompt(cmd: &str, agent: &Agent) -> Option<String> {
    let line = Line::read(cmd, agent);
    let told = !line.unclear && line.gives <= Gives::Prompt && line.given.is_some();
    let words = line.prompt.into_iter().map(|span| (span, String::new()));
    told.then(|| edited(cmd, words.collect(), agent))
}

/// `cmd` with `edits` made, or `agent`'s bare program when nothing is left.
fn edited(cmd: &str, mut edits: Vec<Edit>, agent: &Agent) -> String {
    edits.sort_by_key(|(span, _)| (span.start, span.end));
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
    /// The prompt an option takes, whatever it looks like.
    Prompt,
    /// A word of its own, whatever it looks like, and so is every later one:
    /// `--` came before it.
    Rest,
}

/// An option that would take the next word unless that is an option too: one
/// with an optional value, or with several.
struct Open {
    name: String,
    /// The option, from the end of the word before it.
    span: std::ops::Range<usize>,
    /// Where the first of the options before it starts that would take its
    /// place: `-d` in `-d --worktree -c "fix it"`, or its own start.
    chain: usize,
    /// Its last value, and whether it is the only one. `None` for one whose
    /// value is optional: with a value it takes no more.
    last: Option<(std::ops::Range<usize>, bool)>,
    /// Whether it takes several.
    several: bool,
    /// Whether a resume flag has ended it since.
    ended: bool,
}

/// What to write in place of a stretch of a command line.
type Edit = (std::ops::Range<usize>, String);

/// A command line read for the resume flags of `agent`.
struct Line<'a> {
    cmd: &'a str,
    agent: &'a Agent,
    /// The resume flags in it.
    found: Vec<Selection>,
    /// What else changes when they go.
    edits: Vec<Edit>,
    /// Whether spyc can't tell a resume flag in it from another option's
    /// value, so what the line means without it isn't known.
    unclear: bool,
    /// The words that are the agent's prompt, and a `--` or an option before
    /// them, each from the end of the word before it.
    prompt: Vec<std::ops::Range<usize>>,
    /// What it gives the agent.
    gives: Gives,
    /// Whether it goes to a session that runs already.
    to_a_session: bool,
    /// Whether it runs a command of the agent's own.
    to_a_command: bool,
    next: Next,
    open: Option<Open>,
    /// Options to be written after the prompt they would take, and where the
    /// prompt ends so far.
    moving: Option<(std::ops::Range<usize>, usize)>,
    /// A resume flag went after an option spyc doesn't know.
    doubtful: bool,
    /// How many words of its own the agent was given, once it is named.
    given: Option<usize>,
}

impl<'a> Line<'a> {
    fn read(cmd: &'a str, agent: &'a Agent) -> Self {
        let mut line = Self {
            cmd,
            agent,
            found: Vec::new(),
            edits: Vec::new(),
            unclear: false,
            prompt: Vec::new(),
            gives: Gives::Nothing,
            to_a_session: false,
            to_a_command: false,
            next: Next::Own,
            open: None,
            moving: None,
            doubtful: false,
            given: None,
        };
        // Whether the words here are the agent's. The first command's are,
        // whatever the program is called; a later one's only once the agent is
        // named, and none after a subcommand of the agent's.
        let (mut ours, mut subcommand) = (true, false);
        // Whether what runs before the agent writes to it.
        let mut piped = false;
        let mut end = 0;
        let mut pieces = shell_pieces(cmd).into_iter().peekable();
        while let Some((piece, span)) = pieces.next() {
            let from = std::mem::replace(&mut end, span.end);
            if piece != Piece::Word {
                let operator = &cmd[span];
                if piece == Piece::Separator {
                    line.settle();
                    (ours, subcommand) = (false, false);
                    piped = operator.replace("||", "").contains('|')
                        || (piped && operator.chars().all(|c| c == '('));
                } else if ours && operator.contains('<') {
                    line.gives(Gives::Job);
                }
                // The file a redirection names is none of the agent's words.
                if let Some((_, file)) = pieces.next_if(|(piece, _)| ours && *piece == Piece::Word)
                {
                    end = file.end;
                }
                continue;
            }
            let word = agent.long(unquoted(&cmd[span.clone()]));
            if !ours {
                ours = !subcommand && line.names_the_agent(&word);
                if ours {
                    (line.next, line.open) = (Next::Own, None);
                    (line.doubtful, line.given) = (false, Some(0));
                    if piped {
                        line.gives(Gives::Job);
                    }
                }
            } else if let Some((takes, print)) = line.resume(&span, &word) {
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
                line.resumed(from, span, end, word, id, print);
            } else if matches!(line.next, Next::Value | Next::Prompt | Next::Rest)
                || !word.starts_with('-')
                || word == "-"
            {
                subcommand = line.word(from, span, &word);
                ours = !subcommand;
                line.to_a_command |= subcommand;
                // An option after a subcommand is the subcommand's.
                line.unclear |= subcommand && line.moving.is_some();
            } else {
                line.option(from..span.end, &word);
            }
        }
        line.settle();
        line
    }

    fn gives(&mut self, what: Gives) {
        self.gives = self.gives.max(what);
    }

    fn names_the_agent(&self, word: &str) -> bool {
        word.rsplit('/').next() == Some(self.agent.program)
    }

    /// Whether `word`, at `span`, is a resume flag: whether the next is its
    /// id, and whether it is `-p` too.
    fn resume(&mut self, span: &std::ops::Range<usize>, word: &str) -> Option<(Id, bool)> {
        if matches!(self.next, Next::Value | Next::Prompt | Next::Rest) {
            return None;
        }
        let bundle = (self.agent.bundle)(word);
        let flag = match bundle {
            Bundle::Print(takes) => Some((takes, true)),
            Bundle::Unclear | Bundle::No => (self.agent.selector)(word).map(|takes| (takes, false)),
        };
        if flag.is_none() && bundle == Bundle::No {
            return None;
        }
        let raw = &self.cmd[span.clone()];
        let operand = self.next == Next::Either;
        // With a blank in quotes it is text; else it may be a flag.
        let text = may_be_text(raw, word, false);
        let may_be_a_value = operand && may_be_text(raw, word, true);
        self.unclear |= !text && (may_be_a_value || flag.is_none());
        flag.filter(|_| !text && !may_be_a_value)
    }

    /// The resume flag `word` at `span`, the word before it ending at `from`
    /// and its id, if it has one, at `end`.
    fn resumed(
        &mut self,
        from: usize,
        span: std::ops::Range<usize>,
        end: usize,
        word: String,
        id: Option<String>,
        print: bool,
    ) {
        if print {
            self.gives(Gives::Job);
            self.settle();
            self.open = None;
            self.edits.push((span.clone(), "-p".to_owned()));
        } else {
            self.doubtful |= self.next == Next::Either;
        }
        if let Some(open) = &mut self.open {
            open.ended = true;
        }
        self.next = Next::Own;
        self.found.push(Selection {
            span: if print { span.end } else { from }..end,
            word,
            id,
        });
    }

    /// The option `word`, at `span` from the end of the word before it.
    fn option(&mut self, span: std::ops::Range<usize>, word: &str) {
        self.settle();
        let chain = self.open.take().map_or(span.start, |open| open.chain);
        self.doubtful = false;
        if word == "--" {
            self.next = Next::Rest;
            self.prompt.push(span);
            return;
        }
        let (name, takes, attached) = self.agent.reads(word);
        self.to_a_session |= self.agent.sessions.contains(&name);
        // Text joined to an option spyc doesn't know may be a prompt, and the
        // shell makes words of its own of a substitution outside quotes.
        if attached
            && ((takes.is_none() && word.contains(char::is_whitespace))
                || substitutes(&self.cmd[span.clone()]))
        {
            self.gives(Gives::Unknown);
        }
        match takes {
            Some(Takes::OneShot) => self.gives(Gives::Job),
            Some(Takes::Prompt) => {
                self.gives(Gives::Prompt);
                self.prompt.push(span.clone());
            }
            _ => {}
        }
        let takes = takes.filter(|_| !attached);
        self.next = match takes {
            Some(Takes::Value | Takes::Values) => Next::Value,
            Some(Takes::Prompt) => Next::Prompt,
            None if !attached => Next::Either,
            _ => Next::Own,
        };
        if let Some(Takes::Values | Takes::Optional) = takes {
            self.open = Some(Open {
                name: name.to_owned(),
                span,
                chain,
                last: None,
                several: takes == Some(Takes::Values),
                ended: false,
            });
        }
    }

    /// `word`, at `span`, a value or a word of the agent's own, the word
    /// before it ending at `from`. Whether it is a command of the agent's.
    fn word(&mut self, from: usize, span: std::ops::Range<usize>, word: &str) -> bool {
        let rest = self.next == Next::Rest;
        let asked = self.next == Next::Prompt;
        let either = self.next == Next::Either;
        let several = (self.open.as_ref()).is_some_and(|open| open.several && !open.ended);
        let raw = &self.cmd[span.clone()];
        // The shell may make options of a word it expands.
        let (expands, substitutes) = (expands(raw), substitutes(raw));
        let own = from..span.end;
        self.unclear |= self.doubtful;
        if let Some((_, end)) = &mut self.moving {
            *end = span.end;
        }
        let value = matches!(self.next, Next::Value | Next::Either)
            || self.open.as_ref().is_some_and(|open| !open.ended);
        match self.open.take() {
            Some(open) if open.ended => self.keep_from(&open, span.end),
            Some(open) if open.several => {
                let last = Some((span, open.last.is_none()));
                self.open = Some(Open { last, ..open });
            }
            _ => {}
        }
        self.next = if rest { Next::Rest } else { Next::Own };
        if value {
            if either || (substitutes && !several) {
                self.gives(Gives::Unknown);
            }
            return false;
        }
        if asked {
            self.prompt.push(own);
            if expands {
                self.gives(Gives::Unknown);
            }
            return false;
        }
        let Some(given) = self.given else {
            self.given = self.names_the_agent(word).then_some(0);
            return false;
        };
        self.given = Some(given + 1);
        let first = !rest && given == 0;
        if first && self.agent.jobs.contains(&word) {
            self.gives(Gives::Job);
            return true;
        }
        if first && self.agent.commands.contains(&word) {
            self.to_a_session |= self.agent.sessions.contains(&word);
            return true;
        }
        if expands {
            self.gives(Gives::Unknown);
        } else if word != "." {
            // `claude .`, typed as an editor takes it, asks for nothing.
            self.gives(Gives::Prompt);
        }
        self.prompt.push(own);
        false
    }

    /// Keep the word ending at `end` from `open`, which a resume flag did till
    /// now. Its last value is joined to it, so no word after is one:
    /// `--add-dir=a "fix it"`. One with no value, or whose last the shell may
    /// make several words of or find a home in, which it wouldn't there, is
    /// written after the word instead, and any that follow it.
    fn keep_from(&mut self, open: &Open, end: usize) {
        let Some((last, only)) = &open.last else {
            self.moving = Some((open.chain..open.span.end, end));
            return;
        };
        if expands(&self.cmd[last.clone()]) {
            self.moving = Some((open.chain..last.end, end));
        } else if *only {
            self.edits.push((open.span.end..last.start, "=".to_owned()));
        } else {
            let joined = format!("{}=", open.name);
            self.edits.push((last.start..last.start, joined));
        }
    }

    /// Write the option being moved, and any whose place it would leave to the
    /// words, where those words end. The resume flags among them go.
    fn settle(&mut self) {
        let Some((options, end)) = self.moving.take() else {
            return;
        };
        let mut moved = String::new();
        let mut from = options.start;
        let flags = self.found.iter().map(|flag| flag.span.clone());
        let flags = flags.filter(|flag| options.contains(&flag.start));
        for flag in flags.chain(std::iter::once(options.end..options.end)) {
            moved.push_str(&self.cmd[from..flag.start]);
            self.edits.push((from..flag.start, String::new()));
            from = flag.end;
        }
        self.edits.push((end..end, moved));
    }
}

/// Whether the shell may read the word `raw` as anything but one word, the
/// same wherever it stands: a `~` that begins it, or a glob, a brace or an
/// expansion outside quotes.
fn expands(raw: &str) -> bool {
    raw.starts_with('~')
        || outside_quotes(raw, |rest| rest.starts_with(['*', '?', '[', '{', '$', '`']))
}

/// Whether `raw` has a command substitution outside quotes, whose output the
/// shell splits into words.
fn substitutes(raw: &str) -> bool {
    outside_quotes(raw, |rest| rest.starts_with("$(") || rest.starts_with('`'))
}

/// Whether `found` holds for `raw` from any character that is outside quotes
/// and not escaped.
fn outside_quotes(raw: &str, found: impl Fn(&str) -> bool) -> bool {
    let (mut quote, mut escaped) = (None, false);
    raw.char_indices().any(|(i, c)| {
        if std::mem::take(&mut escaped) {
            return false;
        }
        match c {
            '\\' if quote != Some('\'') => escaped = true,
            '\'' | '"' if quote.is_none() => quote = Some(c),
            _ if quote == Some(c) => quote = None,
            _ => return quote.is_none() && found(&raw[i..]),
        }
        false
    })
}

/// Whether `raw`, which reads as the resume flag `word`, may be text that only
/// begins as one: `-reply in French`. An option spyc doesn't know may take a
/// value, so an `operand`, the word after one, goes only when written without
/// quotes and either a flag by itself, a long one, or joined to a session's
/// UUID.
fn may_be_text(raw: &str, word: &str, operand: bool) -> bool {
    let quoted = !raw.starts_with('-');
    let joined = !word.starts_with("--") && !matches!(word, "-r" | "-c" | "-s");
    if !operand {
        return quoted && joined && word.contains(char::is_whitespace);
    }
    let id = word.trim_start_matches(['-', 'c']).trim_start_matches('r');
    let id = id.strip_prefix('=').unwrap_or(id);
    quoted || (joined && !crate::state::sessions::is_uuid(id))
}

/// `raw`, a shell word, as the program reads it: without its quotes. One
/// holding an expansion `shlex` can't read is left as written.
pub(super) fn unquoted(raw: &str) -> String {
    match shlex::split(raw).as_deref() {
        Some([word]) => word.clone(),
        _ => raw.to_string(),
    }
}

/// What a stretch of a shell command line is, by [`shell_pieces`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Piece {
    /// A word, its quotes and expansions included.
    Word,
    /// A redirection's operator, and the descriptor it names.
    Redirect,
    /// What ends a command: `;`, `&&`, `|`, a parenthesis, a newline.
    Separator,
}

/// `cmd`'s words and operators, in order, by their bytes in it. Every split is
/// at an ASCII byte, so each range is a slice of `cmd`.
pub(super) fn shell_pieces(cmd: &str) -> Vec<(Piece, std::ops::Range<usize>)> {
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
pub fn claude_fork_command(cmd: &str, sid: &str) -> anyhow::Result<String> {
    anyhow::ensure!(
        !Line::read(cmd, &CLAUDE).unclear,
        "spyc can't tell this tab's resume flag from another option's value"
    );
    Ok(format!(
        "{} --resume {sid} --fork-session",
        command_without_resume(cmd)
    ))
}

/// `^a F` for codex: `codex fork <uuid>` starts a new thread from `sid`'s.
pub fn codex_fork_command(cmd: &str, sid: &str) -> anyhow::Result<String> {
    super::codex_command::fork(cmd, sid)
}

/// The conversation an agy command resumes by id: `--conversation <id>` or
/// `--conversation=<id>`, or its aliases `--resume` and `-r`. `None` for
/// `--continue`, which names none.
pub fn agy_conversation_in_command(cmd: &str) -> Option<String> {
    Line::read(cmd, &AGY)
        .found
        .into_iter()
        .find_map(|selection| {
            let joined = selection.word.split_once('=');
            let named =
                joined.filter(|(flag, _)| matches!(*flag, "--conversation" | "--resume" | "-r"));
            named.map(|(_, id)| id.to_owned()).or(selection.id)
        })
}

/// Strip Antigravity's resume selectors from a command line: `--conversation
/// <UUID>`, by any of its names, and `--continue`, whose alias `-c` takes no
/// value, so the argument after it stays. Each also has its `--flag=value`
/// spelling.
pub fn command_without_agy_resume(cmd: &str) -> String {
    without_resume(cmd, &AGY)
}

/// Strip zot's resume flags so a saved baseline restores cleanly:
/// `-c`/`--continue` and `-r`/`--resume`, neither of which names a session.
/// `-s NAME` and `--session PATH` do, and stay.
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
    printed: &[String],
    cwd: &std::path::Path,
    pane_spawn_epoch_secs: u64,
    claimed: &std::collections::HashSet<String>,
    home: &std::path::Path,
) -> (Option<String>, Option<String>) {
    use crate::state::sessions as s;

    let resolved: (Option<String>, Option<String>) = (|| {
        if let Some(tok) = s::extract_claude_resume_token(printed) {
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
    use super::{AGY, CLAUDE, command_without_resume, without_prompt};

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
            (
                r#"claude --debug -c "fix it""#,
                r#"claude "fix it" --debug"#,
            ),
            (
                r#"claude -w -r ID "fix it" --model opus"#,
                r#"claude "fix it" -w --model opus"#,
            ),
            (
                "claude -d -c --worktree -r ID fix",
                "claude fix -d --worktree",
            ),
            (
                "claude --add-dir a -w --verbose -d -c fix",
                "claude --add-dir a -w --verbose fix -d",
            ),
            ("claude --add-dir a -d -c fix", "claude fix --add-dir a -d"),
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
            // The option would go after the subcommand, which has its own.
            "claude --debug -c mcp list",
        ];
        stripped_to(&lines.map(|line| (line, line)));
    }

    /// `-cd api` gives `-d` a value and is a resume too: spyc says it can't
    /// tell, so the tab is held.
    #[test]
    fn a_resume_typed_in_one_word_with_an_option_is_unclear() {
        for (line, unclear) in [("claude -cd api", true), ("claude -c -d api", false)] {
            let tab: crate::state::sessions::SavedTab = serde_json::from_value(serde_json::json!({
                "command": line, "label": "claude", "cwd": "/tmp", "agent_kind": "claude"
            }))
            .unwrap();
            assert_eq!(super::resume_is_unclear(&tab), unclear, "{line}");
        }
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

    /// The prompt goes where spyc knows every word: a prompt is what no option
    /// takes. The resume flags stay, for the stripper.
    #[test]
    fn a_line_loses_its_prompt_and_nothing_else() {
        let wrong: Vec<String> = [
            (r#"claude "fix the tests""#, "claude"),
            // No command of claude's: it comes after a word of the prompt.
            ("claude fix agents", "claude"),
            (
                r#"claude --model opus "fix it" --verbose"#,
                "claude --model opus --verbose",
            ),
            (r#"claude --debug -c "fix it""#, "claude --debug -c"),
            ("claude --debug api hi", "claude --debug api"),
            ("claude --add-dir a b -c hi", "claude --add-dir a b -c"),
            (r#"claude --name -r "fix it""#, "claude --name -r"),
            ("claude --ide -- -r what", "claude --ide"),
            (r#"claude "$(cat todo.md)""#, "claude"),
            (
                "cd x && claude hi 2>err.log; exec zsh",
                "cd x && claude 2>err.log; exec zsh",
            ),
            ("claude --model opus", "claude --model opus"),
            ("claude | tee log", "claude | tee log"),
            ("claude mcp serve", "claude mcp serve"),
            ("claude .", "claude"),
        ]
        .iter()
        .filter(|(cmd, want)| without_prompt(cmd, &CLAUDE).as_deref() != Some(*want))
        .map(|(cmd, _)| format!("{cmd} => {:?}", without_prompt(cmd, &CLAUDE)))
        .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert_eq!(without_prompt("agy hi -c", &AGY).as_deref(), Some("agy -c"));
    }

    /// Where a prompt may be something else, or isn't a word, spyc takes none.
    #[test]
    fn a_prompt_spyc_cant_tell_is_left() {
        let taken: Vec<&str> = [
            "claude -p hi",
            "claude --print=x",
            "claude -cp hi",
            "claude --unknown hi",
            "claude --unknown -c hi",
            "claude $OPTIONS",
            "claude < todo.md",
            "claude <<< hi",
            "cat todo.md | claude",
            "claude ultrareview",
            "claude $(cat todo.md)",
            "my-claude hi",
        ]
        .into_iter()
        .filter(|cmd| without_prompt(cmd, &CLAUDE).is_some())
        .collect();
        assert!(taken.is_empty(), "{taken:#?}");
        assert_eq!(without_prompt("agy -i $(cat todo.md)", &AGY), None);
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
