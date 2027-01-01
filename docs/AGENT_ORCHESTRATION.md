# Agent orchestration & awareness

How spyc helps you — and the coding agents in its panes — **know what each agent
is doing** and **coordinate so concurrent agents don't collide**. This is the
user- and agent-facing reference for the shipped system; the design history +
rationale live in the archived charter
([`docs/archive/AGENT_AWARENESS_PLAN.md`](archive/AGENT_AWARENESS_PLAN.md)).

Two halves:

- **Awareness** — a live status dot per agent tab ("which agent needs me?"), a
  desktop ping when one blocks/finishes, and session restore that brings each
  agent's conversation back.
- **Coordination** — agents declare the file scope they're touching and can
  *wait* on a conflicting merge, so a fleet of agents serializes instead of
  racing (the merge-train problem).

Coordination is in one spyc's memory, driven by MCP. Every agent pane in one
spyc shares that spyc's MCP socket, so one in-memory view coordinates them all.

---

## 1. Activity dots — "which agent needs me?"

Each **agent** pane tab carries a live dot in the divider. Its state comes from
four tiers, with a visible-approval override for Codex and agy:

1. **Semantic self-report** (best) — the agent calls the `report_status` MCP tool
   (or its lifecycle hook does): `working` / `blocked` / `done` / `waiting` /
   `idle`.
2. **The program's own report** — anything running in the tab can say what it is
   doing with OSC 7501 (`working`, `blocked`, `done`, `error`, `idle`): Codex
   does unasked, and Claude Code and agy do once spyc answers their support
   query at start-up. This is also the only way a tab running no agent spyc
   knows, a shell tab running a build or a deploy script, gets a dot:
   `printf '\e]7501;state=blocked:kind=permission:app=deploy\e\\'` turns it red
   and pings "needs you: permission". A new shell prompt (OSC 133) ends
   `working` and `blocked`, and so does the shell coming back in front of a job
   that reported them (it ended, `^C` stopped it, or `^Z` put it aside); `done` and `error` stay
   until you settle the tab. Claude Code says `working` once as a turn starts and
   nothing more until it ends, on an interrupt too, so a long turn keeps its dot
   and its project's chip after the `working` report from its hook runs out,
   whether or not its project is in view. Claude Code runs no hook when it is
   interrupted but says `idle`, so an `idle` that comes after a `working` report
   turns the dot to idle at once, wherever the interrupt came from, or once a
   subagent's question is answered. It never takes a `blocked` off.
3. **Scrape fallback** — for a state an agent's hooks can't report, spyc reads
   its *visible screen* for a known prompt: agy's tool approval or Codex's
   complete command, file-edit, MCP-tool and network approval forms. Codex scans
   within 250 ms of the first pending repaint; agy waits for quiet.
   A verified approval prompt in Codex or agy temporarily overrides a
   non-blocked report; semantic question/agent blocks retain precedence.
4. **Output timing** — with none of the above, output flowing = `working`,
   silence = `idle`.

Codex, Claude and agy retain semantic reports (`working`, `waiting`, `done`,
`blocked`) through output and footer redraws. Silent tool waits do not erase
Codex or Claude `working`, and TUI redraws after a `Stop` hook do not erase
`done` or `waiting`; the default five-minute TTL (one hour for `waiting`)
remains a backstop, past which the program's own report decides, and newer
reports replace older ones. Because agy ends a
turn only through `Stop` (missing on agy `< 1.1.10` or if the hook is dropped),
an agy `working` report yields to output timing once the pane has been quiet
for 15 seconds after the report, the pane's last output, or the answer to an
approval prompt. While a turn runs, agy redraws its spinner about every 100 ms,
so a live turn is never that quiet ([HARNESS.md](HARNESS.md) records the
probe). A reported `idle` (codex's `Interrupt` or agy's `USER_CANCELED`
`Stop`, say) holds through redraws as the others do. Timing-only
`idle` means quiet, not proof that a turn stopped or finished. A Claude turn
that ends on an API error fires `StopFailure` instead of `Stop`; its hook
reports `blocked`, which pings, with a note naming the error (`stopped: rate
limit`), since that turn won't resume by itself. A `StopFailure` that arrives
after the turn already ended, from a request outside any turn, is recorded but
not applied, so an idle tab stays `done`. A turn that finished background work
starts is a turn like any other: Claude fires `UserPromptSubmit` as it wakes, so
one that fails on its first request turns the tab from `waiting` to `blocked`.

**Glyphs** (shape = liveness, colour = urgency):

| Dot | Meaning |
|-----|---------|
| heat-pulse `●` (pepper→ember) | **working** — output flowing or a `working` report |
| quiet `·` | **idle** |
| steady **red** square `■` | **blocked** — waiting on you ("needs me") |
| steady **red** cross `✕` | **error** — a program reported that it failed (OSC 7501); pings as blocked does, and stays until you settle the tab |
| calm **teal** square `■`, a `◊` in mono | **done** — finished a turn; one that landed while its tab was out of view stays teal until the tab is in view |
| steady **blue** hollow circle `○` | **waiting** — turn over, but background work the agent started will wake it |
| `💤` | `^z`-suspended |
| **grey** or **red** `✕`, **amber** `?` | `✕`: the program has ended, well or with an error or by a signal. `?`: spyc doesn't know how it ended, or whether it has ([what the tab says then](features/pane.md#what-a-tab-says-when-its-program-has-ended)). It takes the place of any mark above |

Semantically reported `blocked` is **latched**: it stays red until you settle the prompt in that pane —
**Enter** to answer it, **Esc** or **`^c`** to dismiss it — or the agent files a
newer report. In a Claude Code tab each question waits by itself: a key ends the
one in front, and what the main agent does next ends its own, not a subagent's
([below](#each-question-waits-by-itself)). No timer or stray output bounces it off. `^[` counts as
**Esc** where the program gets the same byte for both. One that asked for the kitty keyboard
protocol gets a key of its own, and what it does with that isn't known, so there `^[` leaves the
dot as it is. The dismissal keys count
because no hook reports one: Claude Code ends a declined turn as a user
interrupt, and `Stop` doesn't fire on an interrupt, so by the hooks alone the
keystroke is the only signal spyc gets.

### Claude Code's session file mends the dot

Three things run no hook in Claude Code: a question answered, a turn
interrupted, and a queued prompt's own turn starting. Its session file has a
line for each. While the [agent strip](config/agent-hud.md) shows for a Claude
Code tab, as it does by default, spyc follows that file, woken by a watch, and
mends the dot by it (`src/agent/turn_facts.rs`):

| The file says | The dot |
|---|---|
| a turn began that no hook has named (`turnPromptId`), after the one the dot is about | `done`, `idle` or `waiting` turns to `working`: a queued prompt's turn. Its `Stop` hook ends it, or the file's `turn_duration` |
| the turn was interrupted | `working` turns to `idle`, though spyc saw no key |
| the call a question is about started, ended or was refused | that question is off. With the last one `blocked` turns to `working`, or to what the main agent said since |
| a subagent that asked has finished | its questions are off, in the same way |
| the turn was interrupted, as when a tool is refused with no reason given | the questions of every call this file has are off. With the last one `blocked` turns to `idle` |

**Each question is tied to its own call.** A question's hook names no call, but
it has the call's tool and input, and so has the call's line in the file. A
subagent has a file of its own beside the session's, which spyc follows too. Its
hook names it (`agent_id`), so its question is held against that file alone. The
reporter sends spyc a hash of the two, never the command, and spyc makes the same
hash of each call it reads (`src/agent/call_hash.rs`). So another call takes no
question off, though another agent's does the very same, nor does a number:
**pressing one changes nothing by itself**, since it may be typed into a text the
question takes. **Enter**, **Esc** and **`^c`** settle the question in front at
once, as above. A question of the agent's own
(`AskUserQuestion`, a plan) needs its result: its call may start as it is
shown.

**Calls that do the same can't be told apart**, so while one of them hasn't
started, one question about them stays open, whichever it is about.

**A question that is tied to no call stays red until the main agent's next hook
that isn't a question, or one of those three keys.** That is every question of a
subagent whose hook doesn't name it; one whose hook sent no hash, from an older
`spyc`; one whose call is over 256 KB, a longer line than spyc reads; and one
whose call had started before the file was first read or when it was replaced, or
came before the last 32 calls.

A turn is matched by its prompt's id, which the hooks carry too; no time is
compared. What can't be placed leaves the dot as it was. It can still be wrong:

- **Red while the agent works:** until the file's line is read, which for a
  subagent's call may be its result alone; after the answer to a question tied to
  no call; until the next `Stop`, for a question of a subagent that ended with an
  interrupted turn and whose files don't say so.
- **Not red while the agent waits:** a call of an agent's own that needed no
  approval does what the one it asks about does, and its lines are read after the
  question was asked and before those of that call. The main agent's does the
  same as a subagent's whose hook doesn't name it. Enter typed into a question's
  text, before its last answer. With the strip off, a number typed into the first
  question's text, then Enter, ends the second's too.
- **Done while a queued turn works:** until the file's line is read; and for the
  whole of it, when the turn before it was interrupted and the line that began it
  wasn't read, or that line was over 32 turns ago. An older turn that is still
  open in the file was cut off, so where the order isn't known the tab stays
  `done`, which has you look. A turn whose first line wasn't read (one over
  256 KB, as a pasted screenshot makes it, or more than 16 MB back as the file is
  first read) and that ended orders the next: a turn begun after it counts as
  queued.
- **Working after a short turn:** a conversation cut off and resumed reads
  `working` until the file's line of the new turn is read, when its file was first
  read more than 16 MB back from inside the turn before the one cut off.
- **Working after the end:** a queued turn whose `Stop` hook didn't run, until the
  file's own end of the turn.

**Every other tab keeps to its hooks, its keys and its output:** the strip off
(`:agent hud off`) or without room; an image over the whole window, until it
closes; a tab out of view, until it is in view and its file is read; a new
session whose file isn't there yet when a hook reports, until the next report; a
remote tab; another agent; and, for its turns, a Claude Code whose hooks name no
`prompt_id`. There:

- **A tool allowed or refused by its number stays red** until the next hook, or
  Enter, Esc or `^c`. The number may have been typed into a text while the question
  still waits, so spyc doesn't guess.
- **A queued prompt's turn reads `done`** until that report runs out after five
  minutes. From there it goes by what Claude says of itself, or by its output.

**Without spyc's hooks** a tab shows what Claude says of itself (OSC 7501), and
stays red while that is `blocked`, whatever number is typed. No recording shows
whether Claude says so at each question. Where it says nothing, only output
counts, and a Claude that waits for you reads as idle: install the hooks.

#### Each question waits by itself

The main agent and its subagents each keep their own questions, and the dot is
red while any of them waits. The main agent may stop, be prompted or be woken
meanwhile: what it says is kept, and shows once the last question is over. A
question of the main agent's own ends with its next hook that isn't one. A
subagent's ends with the first of these:

- its call started or ended, by its file, while the strip follows it
- the subagent finished, by its file, while the strip follows it
- a `Stop` of the main agent whose list of background work leaves it out, or has
  no list. This needs no strip, and every subagent that ends wakes the main agent
  to a turn that has a `Stop`. It takes the `id` in that list for the hook's
  `agent_id`; no recording of a subagent's question has shown that they are the
  same. If they differ, the question's red ends too early, at that `Stop`
- **Enter**, **Esc** or **`^c`**, when it is in front: the first asked. **Esc** or
  **`^c`** at a question of the main agent's own ends its turn, and so all of its
  own
- the main agent's next hook, or the next of those three keys, when a key that may
  have answered it was pressed and no file is followed that would say so: a digit,
  a letter, **Shift-Tab** or a paste. An arrow, a page key, a `^` chord, the mouse
  or a focus report isn't one. A key counts for the first question that none has
  yet
- the program ends

So a question answered where spyc sees neither a key nor the file, by the mouse
with the strip off, say, is red until its subagent ends, or you press Enter. A
hook that names no agent is taken for the main agent's, so with an older Claude
Code any question ends with the next hook.

**A tab made a task** (`:pane-to-task`) keeps its questions and its reports, and
its agent's hooks still land there. A task shows no dot. Under `:fg` the keys
that answer a question in a tab answer it too. Once it is a tab again the dot is
what the agent last said, red if a question waits. The tab's screen is kept too,
and read again then, for the approvals of Codex and agy that no hook reports. A
task that `^d` or `:upgrade` handed over has its screen from its jar.

**A session file that goes missing** answers nothing, and its questions stay
red. Once it is back it is read again, and answers those whose calls it has.

`:why-status` names the source as `session file` and says how long after the
line's own time it was read.

**`waiting`** is neither the user's turn nor finished: the agent ended its turn
while work it started (a CI watch, a background build, a monitor, a scheduled
wakeup) is still pending, and it resumes by itself when that work wakes it. Two
sources set it:

- **Claude Code and agy say so themselves.** Claude's `Stop` hook payload lists
  in-flight `background_tasks` and pending `session_crons`, and agy's `Stop`
  payload sets `"fullyIdle": false` when background tasks, subagents, or
  scheduled jobs remain in flight, so the reporter turns that turn end's `done`
  into `waiting` when work is pending. For Claude, the reporter keeps only how
  many entries each list had and how many were shells or subagents, never their
  descriptions or commands, and the note reads "2 shells, 1 helper", or "1
  background task" for another kind; for agy, the note reads "background work".
  The page watch Claude keeps open after publishing or watching an artifact
  doesn't count: it wakes the agent only when someone comments. When
  the work finishes, the agent starts a turn by itself, its turn-start hook
  (`UserPromptSubmit` or `PreInvocation`) reports `working`, and the next `Stop`
  decides again.
- **The agent reports it**: `report_status(waiting, note)`, for an agent whose
  hooks can't say (codex) or to name what it waits on ("CI on #641"). The
  agent's note outranks the hook's summary.

`waiting` is how a turn ends, so an agent's own `waiting` sent while its turn is
still open (starting a background watch, then carrying on) is held: the dot
keeps showing the turn, and the wait takes over when the turn's end arrives,
meeting it exactly as below. The hooks say when a turn opens (`working`) and
ends (`done`, a hook's `waiting`, or the `idle` of a cancel: Codex's
`Interrupt`, agy's cancelled `Stop`). A question or Claude's idle nudge changes
neither, and an agent whose hooks report no turn start never has one open, so
its `waiting` applies at once. Any newer report from the agent, or **Enter**,
drops a held wait. `:why-status` shows it as `held`, with its note.

A live `waiting` holds back only a hook's turn end: its `done`, or a cancel's
`idle`. Claude's idle nudge is never a turn end. When a hook can't say whether
work is pending, as with codex's `Stop` and `Interrupt`, `waiting` absorbs the
first turn end, which ends the turn that reported it. The next one means the
agent woke and finished without reporting again, so it applies. A Claude or
agy `Stop` that reports no pending work applies too, a cancelled one included:
nothing will wake the agent. Every other report replaces `waiting`, as does
**Enter** in the pane, which starts the user's own turn. Esc and `^c` don't
retire it: interrupting an agent stops nothing running in the background. So
a wait held for a turn the user cancels shows from the cancel, unless the
cancel says nothing is pending, and never outlives that turn. Claude Code
reports no cancel (`Stop` doesn't fire on an interrupt), so its turn, and a
wait held for it, ends where its followed session file says so, else at its
next `Stop`, which decides from its own lists.
Entering `waiting` fires no notification; the `done` or `blocked` ping fires
when the work actually ends.

**Auto-reporting.** So it works without the agent choosing to call the tool, spyc
installs lifecycle hooks that run `spyc --report-status` (prompt-submit→working,
needs-permission→blocked, turn-end→done, or `waiting` when Claude's or agy's
`Stop` reports pending work), once, in each agent's own user
configuration: **claude** (`~/.claude/settings.json`), **codex**
(`$CODEX_HOME/hooks.json`), **agy** (`~/.gemini/config/hooks.json` —
working/done, plus blocked for `ask_question`, with `Stop` remapping `done` to
`waiting` or `idle`; agy has no tool-approval event, so that half of `blocked`
comes from spyc reading the approval prompt off the pane).

Codex also reports `idle` through its `Interrupt` hook when the main turn is
cancelled, and agy's `Stop` hook remaps `done` to `idle` when its payload
reports `"terminationReason": "USER_CANCELED"`; either ends the turn. No
general tool-completion hook clears `blocked`: a concurrent tool finishing is
not proof that a separate permission/question prompt was answered.

A hook runs the installed spyc, which may be newer than the spyc that owns the
tab, so a report can name a state that spyc doesn't know. It counts as
`working`, the nearest known state, so the dot moves rather than staying put.
An empty state, or `unknown`, is still refused.

agy's `done` needs **agy >= 1.1.10** (earlier versions evaluated `hooks.json`
after their own termination checks, so the `Stop` handler spyc installs was
unreachable; when `Stop` never arrives, agy's `working` report yields to output
timing after 15 seconds of pane silence instead of pulsing for
its full five-minute TTL), and its
`waiting`/`idle` `Stop` remaps read `fullyIdle` and `terminationReason` from
`exa.hooks_pb.StopHookArgs` (confirmed by probe on agy 1.4.5).

agy waits on the user in **two** different ways, and they need different instruments:

| agy waits via | signal | why |
|---|---|---|
| its `ask_question` tool | `PreToolUse` hook, matcher `ask_question` | it's a real tool, so a hook sees it exactly when it's called |
| its tool-permission and file-edit prompts (`Run this command?`, `Allow calling this tool?`, `Allow access to this file?`, `Accept this file edit?`), and the `Requested Permission (Editable):` editor `ctrl+g` opens over a command's | screen scrape | no event fires for them, in any agy version |

`PreToolUse` cannot be widened to cover the second. A handler must answer with a
`decision` (`allow`/`deny`/`ask`/`force_ask`), so matching every tool would put spyc
in charge of agy's permissions; scoped to `ask_question` the `allow` is a no-op,
because that tool was always going to wait for you. Omitting the answer is worse
than either: agy re-drives the tool, which ran a probe turn to 17 invocations before
it timed out, never reaching `Stop`. spyc's handler therefore prints its decision
unconditionally and discards the reporter's own output to keep stdout pure JSON.
It asks first — a `[Y/n]` on the first launch of each agent, saved for every
project; change it later with **`:hooks on|on!|off|ask <agent>`**. Only `y`/`n`
answers it: the prompt is raised
after the pane has focus, so any other key defers (saving nothing, asked again
next launch) and goes to the agent, rather than being eaten by a dialogue the
user was not typing at.

**Debug:** **`:why-status`** opens a pager with the active tab's state + source,
then its full derivation (the source is `self-reported`, `program-reported` for
OSC 7501, `scrape-fallback`, `output-timing` or, once its program has ended,
`process-exit`); **`:activity dump`** opens one with every pane's, in
every open project. While several are open, each project's tabs are under its
heading (`project web`, the one in view marked `(in view)`), and each MCP
connection names the project it acts on, `(closed)` once that has closed. A
live report's note shows in both, so a `waiting` tab says what it waits on.

The dump retains the last received semantic report after expiry or dismissal;
its source can be a hook or the agent itself. Hook diagnostics separate the
reporter marker found in a file, presence before launch, and known post-launch
config changes requiring a restart. These facts do **not** establish loading,
execution or trust. Codex needs project trust and review of new/changed hooks
in `/hooks`; spyc neither approves them nor edits trust records. See the
[official Codex hooks documentation](https://learn.chatgpt.com/docs/hooks).

`:activity dump` also retains up to eight bounded hook-event summaries per
pane, oldest first, after status expiry or dismissal. A restart clears them.
The reporter forwards only event/tool names, notification subtype and available
turn/prompt/call/subagent ids; it excludes arguments, prompts, response text and tool output.
A question's report also has the hash of its call, which spyc keeps in memory
while the question is open: no dump, trace or saved file has it, since a short
command can be guessed from its hash.
A `blocked` report's label (`claude needs you: Bash`) is drawn from these names
alone, never from tool input or the agent's own note.
Control characters, malformed identifiers and oversized fields are discarded.
`--status-trace` logs this sanitized metadata instead of the raw stdin payload.

Beside the metadata, the reporter sends the conversation id (claude's
`session_id`, agy's `conversationId`) and, for a hook whose environment names an
absolute `CLAUDE_CONFIG_DIR`, that directory as `claude_home`; the trace says
only that it was set. A Claude tab's conversations are filed under its Claude
home, so the HUD, `^a v`, `^a g`, saves and `-r` read the one its claude runs
with, a wrapper's included. Until its first report, a tab reads the
`CLAUDE_CONFIG_DIR` its pane shell exported at launch, else spyc's own (its
`CLAUDE_CONFIG_DIR`, else `~/.claude`). A save records a tab's own home, so `-r`
resumes the conversation from it. A Claude Code hook, which claude runs with
`CLAUDECODE=1`, also names the credential claude sends requests with as
`claude_credential` (`login`, `api-key`, `bedrock`, …), decided in claude's own
environment by `src/agent/claude_credential.rs`; no key leaves the reporter.
The reporter streams the complete hook JSON and retains only a fixed set of
root metadata fields; a large patch, heredoc or answer does not erase later ids.
The 8 KiB limit applies to normalized metadata, not raw stdin. String capture is
bounded and nesting is limited to 128 levels; malformed documents produce no
partial metadata. Arguments and responses are skipped without being retained.
This is claimed metadata, not authenticated hook provenance. Missing metadata
can mean an older reporter or an absent/malformed payload, not a missing hook.

The current official hook contract supplies `tool_use_id` for `PreToolUse` and
`PostToolUse`, but does not list it for `PermissionRequest`. An absent id stays
absent. A generic tool completion cannot establish which permission/question
was answered. No broad tool-completion hook is added; narrowly correlated
question recovery is described below.

### Codex question-tool recovery

Codex's `request_user_input` tool has narrowly matched `PreToolUse` and
`PostToolUse` reporters. A start reports `blocked`; successful completion
restores `working` only when pane, session, turn and call match a pending
question. The first valid correlated start supersedes a preceding generic
agent block, such as the agent's announcement that it is about to ask. A generic
block received while any question is pending remains independent and retains
attention after completion; duplicate or additional starts cannot clear it.
Enter alone does not clear an identified question, and unrelated or late
completions are recorded as unapplied with a reason in `:activity dump`.

Correlation is bounded to eight pending questions per pane, with overflow
remaining blocked until a lifecycle or explicit agent report. It is reset for
replaced panes and never stores question arguments or answers. The hook wire
values require a capable host and metadata-bearing reporter; older components
cannot silently apply an uncorrelated completion. Restart Codex and review both
new hooks in `/hooks`; spyc never approves them or edits trust records.

This instruments the question tool's attempt/completion, not authenticated
proof that a dialogue opened. Invalid/cancelled calls may have no post event;
`Stop`, `Interrupt` or an explicit newer report retires the wait. Correlated semantic
permission completion cannot be correlated because `PermissionRequest` has
no call id. It runs before hook decisions, automatic review or a human dialogue,
as shown by the exact-version
[permission event](https://github.com/openai/codex/blob/rust-v0.160.1/codex-rs/hooks/src/events/permission_request.rs)
and [review path](https://github.com/openai/codex/blob/rust-v0.160.1/codex-rs/core/src/tools/approvals.rs).
Metadata-bearing permission reports are recorded as observational
(`not applied: PermissionRequest precedes review; human wait unverified`). They
cannot latch blocked or interfere with a later question. The existing hook
command remains unchanged, preserving its trust hash; the host and reporter
on `PATH` must both support lifecycle metadata.

Command, file-edit, MCP-tool and network approvals use a narrow fallback:
known required phrases and a complete default footer at the current viewport
bottom temporarily override a non-blocked report. Native word wrapping is
accepted; missing required text, changed forms and old dialogues above the
composer are not inferred. Codex scans within 250 ms of the first pending
repaint, so continuous redraws cannot postpone detection indefinitely.
`:why-status` and `:activity dump` identify `scrape-fallback` as the source.
The silent-work report remains stored and resumes after the dialogue closes.
This is UI detection, not semantic permission completion. Network coverage uses
an exact-version upstream UI fixture; a live native network approval remains
an acceptance case. Generic MCP elicitation, extra-permission and stdin-write
approval forms remain uncovered. Explicit agent blocks retain their ordinary input
recovery; identified questions require matching completion instead of Enter.
Real-CLI native question and quiet-after-answer checks passed through the
automated TUI harness with already trusted hooks. Fresh hook trust onboarding
remains a separate acceptance case; see `docs/HARNESS.md` for the driver.

`request_user_input_async` posts a question and returns immediately; its tool
completion does not establish that the user answered. The
[`0.162.1` async handler](https://github.com/openai/codex/blob/rust-v0.162.1/codex-rs/core/src/tools/handlers/request_user_input_async.rs)
and [question editor](https://github.com/openai/codex/blob/rust-v0.162.1/codex-rs/tui/src/bottom_pane/async_questions/state.rs)
keep posting, local answer delivery, skipping and native resolution separate.

spyc recognizes the default native question editor's complete submit/skip/navigation
footer, or its collapsed positive question count and answer hint, at the current
viewport bottom. The dot reads `blocked` with `awaiting async question answer`;
this means the tab needs you, even while Codex continues working. `:why-status`
and `:activity dump` label the source `scrape-fallback`. The latest semantic report
remains stored and resumes when the native view clears. An independent semantic
block keeps precedence and is not retired by a disappearing async view. Expired
reports are not revived, and another pane's view cannot supply attention.

This follows visible attention, not semantic proof of an answer. Native skipping,
queued answers, follow-up input, turn completion or auto-resolution can clear the
view. Quoted history above the composer, clipped views and customized shortcut
labels produce no guess. The existing dirty-viewport scan supplies the bounded
delay; no new hook, question-content store or idle polling is added. Exact-version
[fixture provenance](../tests/fixtures/codex-questions/README.md) and controlled
PTY tests are separate from native CLI acceptance.

### Duplicate Codex hook sources

Codex loads the hooks of every layer it reads — user and project, `config.toml`
and `hooks.json` — and runs them all, merging no duplicates. spyc's hooks live in
the user `$CODEX_HOME/hooks.json`, so a project `.codex/config.toml` or
`.codex/hooks.json` that a spyc before 2.2 wrote reporters into reports each
event a second time. 2.2 took those copies out; one left behind is the user's to
delete (`INSTALL.md`).

A codex tab whose `CODEX_HOME` isn't spyc's gets the hooks in that home too, once
spyc has learned it from the tab. That codex has read its hooks already, so spyc
asks for its restart once the files are written. They are written on a worker, as
each is synced to the disk (#2552), and spyc's end waits for them, 10 seconds at most.

Codex identifies an owned handler by a direct `spyc` invocation (or the
currently resolved reporter executable), a known wire status and the generated
command shape, including its optional trace flag and fail-soft tail. Bare
invocations from older versions are also recognized. Quoted flags, other programs, wrappers, unknown
statuses and extra shell actions are preserved. A non-command handler is never
pruned. This check does not change generated hook commands or trust records.

A running CLI keeps the hook definitions it started with, so a change to them
needs a codex restart, which `:why-status` reports; then review `/hooks`.
Removing a duplicate does not establish single delivery before that restart,
and nothing spyc does approves a hook or infers that a pending question or
permission request was answered.

### How the hooks get written

`src/wiring/` writes them once, into each agent's own user configuration, when
the user says yes to that agent's first-launch `[Y/n]` (or runs `:hooks on
<agent>` / `spyc --install-agents`). All three agents share three properties:

- **Byte-idempotent merge** — spyc splices its entry into the user's existing
  config, keeping their settings and key order. An install that would change
  nothing writes nothing.
- **Refusal over loss** — a file that won't parse is left untouched, a symlink
  is written through, and removal never deletes a file.
- **Reporter ownership** — Claude and agy use the `--report-status` marker.
  Codex additionally requires the direct reporter command shape described above;
  mentioning the flag in another hook does not permit its removal.

For claude the same consent also wraps its `statusLine`, the only place Claude
Code shows its plan's rate limits and context window: `spyc --statusline`
forwards those numbers to the pane's spyc for the agent HUD, and the `/vim`
prompt's mode for the `Esc` guard, then runs the command the user had, on the
same input, so their line is unchanged. With no
statusline configured, spyc's prints nothing. `:hooks off claude` puts the
user's command back exactly; a later `/claude-hud:setup` or similar is wrapped
again at the next startup refresh.

The commands never vary, so claude's collapsing of identical handlers and
agy's of named sets keep a leftover project copy from reporting twice; codex
merges nothing, so a codex copy left behind does report twice. Agents that read
their hooks once at startup (codex, agy) are flagged for a restart when an
install changes them.

### Who owns them

Nobody, in the per-instance sense: the reporter targets whichever socket the
*pane's* env names, so one user-scope file serves every spyc on the machine and
every later session. Nothing is removed at exit, and there is nothing to
refcount. At startup spyc refreshes every wired agent's files, so a moved or
renamed spyc command is caught up; `:hooks off <agent>` is how they come out.

When they *are* missing, `:why-status` and `:activity dump` say so outright
rather than reporting the output-timing fallback as if it were the answer.

---

## 2. Notifications — the ping when an agent needs you

On a tab's transition to **blocked**, **error** or **done**, spyc fires a desktop
notification naming the tab, and its project when several are open — so you can
alt-tab away and get pulled back to the *right* pane. Configured under `[notify]` (see
[`CONFIGURATION.md`](../CONFIGURATION.md)):

- **Desktop ping** — on by default, for all three. Over SSH it routes as
  an OSC-9 terminal escape (reaches your *client* terminal); locally it uses the
  OS notifier.
- **Visual bell** (a spice-heat border pulse) — on by default; **terminal bell**
  — off by default. Rung for another project, it flashes where.

- `suppress_focused_tab` mutes the tab that has the keyboard (off by default —
  spyc-focused ≠ eyes-on-terminal).

**What a blocked agent waits on (#918).** A hook's `blocked` report keeps a
short label from its event (`ReportedStatus::blocked_on`): the tool a
`PermissionRequest` names, `question` for `AskUserQuestion`,
`request_user_input` and `ask_question`, `plan` for `ExitPlanMode`, `mcp` for
another server's `mcp__<server>__…` tool, or a `StopFailure`'s
`stopped: rate limit`. A `permission_prompt` `Notification` names no tool and
keeps the live block's label. The ping reads `claude needs you: Bash`, the HUD's
activity row ends in it, and `Space !` and the tab's menu give it with its kind
(`attention::reason`): `tab 2: permission: Bash`. It goes with the
report that carried it. A screen-scraped wait carries its rule's label
(`DetectionRule::waits_on`: Codex's `command`, `file edit`, `mcp`, `network`,
`question`), or for agy the label of the question its dialog asks
(`agy_approval::APPROVAL_QUESTIONS`), kept as `TabInfo::scrape_waits_on` and
read only while the scrape says blocked; a hook's label wins over it. The
agent's own `blocked` carries none: its note stays out because a desktop ping
can leave the machine.

**What the tool acts on (#918, opt-in).** Under `[notify] blocked_detail`
(off by default; only a trusted rc turns it on) a `PermissionRequest` also
names what its tool acts on: Bash's `description`, or the file name of an
`Edit`/`MultiEdit`/`Write`/`NotebookEdit`. The reporter's payload reader keeps
just those two `tool_input` strings while bytes pass by and makes one line of
them (`status_hook::BlockedDetail`: the first line through `spyc_jar::clean::shown`,
its control and format characters escaped, 60 columns at most). It rides the hook event to spyc with a `blocked` report
alone, and never into the reporter's trace. `waiting::take_detail` takes it off
the event on arrival, so the tab's hook history never holds it, and keeps it on
`ReportedStatus::blocked_detail` only while the option is on; a
`permission_prompt` keeps the live block's, as it keeps its label.
`TabInfo::waiting_for` joins label and detail (`Bash · Run the test suite`) for
the ping, the HUD and `Space !`. `BlockedDetail`'s `Debug` prints none of it,
no session file or diagnostic does, and the event log, which is kept, notes the
label alone (`AppState::flash_info_noting`).

**Seen and unseen (#99).** A tab is in view when it is the active tab of the
project in view and its pane is drawn: not hidden, not zoomed away, not under a
full-frame pager or image. A done that lands on a tab out of view is *unseen*
(`TabInfo::unseen_done`, kept from the first done) until the tab comes into
view, even after the done report decays to idle or the agent exits, and its dot
stays teal meanwhile, or gives way to the mark of the agent's end
(`:activity dump` shows `unseen_done=`). A blocked agent's
wait is timed from when it began (`TabInfo::blocked_since`). Neither is saved.

**The away recap (#919).** While a tab is out of view, `TabInfo::away` keeps
when it left and the done edges since (`ActivityScan::settle_attention`, the
edge that sets `unseen_done`). Seen again with one or more, the tab raises
`Effect::AwayRecap`; the executor gathers its live cwd and, for a Claude tab,
its home and session, and `away_recap.rs`'s worker reads the transcript's end,
longer until it reaches back to when the tab was left, counting tool calls by
name (`≥` when it couldn't reach back), and counts the files git calls changed
whose last write is since then. It lands on `runtime.away_recaps`
(`Wake::AwayRecap`), and the drain flashes it only if the tab is still the one
in view. Tool names only: no input, result or agent text.

**Each project's roll-up (#99).** While several projects are open, each
project's chip in the status bar and its `Space j` row show its most urgent
agent in the tab dots' glyphs: blocked (red `■`), then a done not yet seen
(teal `■`), then working (`●`), then waiting on its own work (`○`, which never
pulses). A project whose agents are idle, or whose done is seen, shows none,
and a `^z`-suspended agent counts for nothing. The terminal title counts the
tabs blocked in the projects out of view: `🌶️: spyc (■2) · SAFFRON_CUMIN`.

**The board (#2424).** `Space b` lists every agent in every project, grouped by
what it needs (`src/app/agent_board.rs`). The agents that need the user are
`attention::in_order`'s, so the board and `Space !` can't disagree. Why is
`TabInfo::waiting_for` with its kind in front (`permission: Bash`, `question`,
`plan`, `error: rate limit`), and an agent's own `blocked` or `waiting` note,
which stays on the screen here. Nothing is read for that which the dot didn't
need: no screen, no transcript. A row's branch and worktree are the tab's, as
`get_spyc_context` gives them, read on a worker for each agent when the board
opens and after the agent prints (`src/app/agent_board/places.rs`), never on a
timer.

The same counts end a row (#2427), from the last turn end's hook, or from
agy's statusline (`TabInfo::background`). A turn that has begun since makes
them unknown, which shows as no count, never as 0.

**Seen and later (#2426).** `s` on the board clears a finished turn as a look at
its tab would, with no recap. `<` puts an agent off: `attention::needs_user`
then says no for it, so `Space !`, the chips and the title all pass it by.
`pane::tabs::Later` counts what an agent has had to say, each new state and
each request or finish that follows another like it, and "later" is given to
one count. So a second permission for the same tool ends it, though the agent
was blocked throughout, and Claude's `Notification` about the first doesn't. No
clock ends it. It is kept in memory only.

**What agents post (#817).** `post_to_board(text, kind?, body?, answers?)` puts
a line, or a whole result, on the project's board, for the user and the project's
other agents. The user answers in the agent's tab. Who posts is the tab the connection
named at `initialize`, as for `report_status`. A call has no argument to name
another. A connection with no tab, or one bound to another project than its
tab's, is refused. A post is a claim, so it is drawn after `says:`, or `asks:`
for a question, as any text can end like one. It is cleaned as a
notification's text is, and nothing acts on it: no dot, notification,
permission or order on the board. `AppState::board_posts`
(`src/agent/board_posts.rs`) takes 10 a minute and 30 an hour from a tab, windows that
slide, and holds what this spyc has read of each project's board. The board is
a file in the state directory that every spyc on the project shares
(`src/state/boards.rs`). A thread of its own writes it, and the agent is
answered once its post is in the file, so what was answered is there after
`:upgrade`, a crash and `spyc -r`. A project with no home has its board in memory
alone, which the answer says. `^a R` gives the tab another id and its posts
go along. The event log says that a post came, its number and its length, never
a word of it. A post asks for no frame of its own. The board in view draws it as it settles
before the loop's next wait, once for all that came, and with the board closed
nothing is drawn.

A `body` keeps its lines and tabs, is else cleaned as a title is and is refused
past 20,000 characters or 64 KiB. It is a stranger's text, so its page is plain
lines with no file behind them (`src/app/agent_board/thread.rs`): the pager
finds no Markdown, picture, link or path to open in it. `answers` names a post
that must be in the file as the answer is written. An answer to an answer joins
the thread of the first post, so threads are one level deep. `x` rewrites the
file without the thread and leaves a line `{"off":38}`. A thread takes six
answers, checked in the file as the answer is written, so two spycs together
can't pass it. `+` leaves a line that lets six more come.

**What agents read.** `read_board(id?, since?)` gives an agent what others of its
project posted (`src/agent/board_reads.rs`). spyc delivers nothing: it tells no
agent of a post, types nothing and starts nothing, and a read answers at once
with what there is. The boards' thread looks at the file first, for what another
spyc wrote. The reader is the tab its connection named, the board is that of the
tab's project, and no argument names another. Each post is an object of its own,
whose fields spyc fills in: the writer by its tab, and `about`, which says that it
is another agent's information, no instruction and no permission. A text is one
JSON string, so one that poses as the user or as a further post stays a string.

| Bound | Number |
|---|---|
| Titles in a read | 20 and 16 KiB, with a count of those left out |
| Bodies in a read | the one asked for by `id`, or one under 2,000 characters if it is all that is new |
| Reads of a tab | 10 a minute |
| Reads that give nothing new | after 3 in 10 minutes, one line that says to stop |
| Answers in a thread | 6, until the user presses `+` |

What was given is marked for the connection, in memory. A program that takes
another's place in a tab starts with nothing read, and after `:upgrade` or
`spyc -r` so does every agent: `since` names the last number it knows. An agent
isn't given its own tab's posts as new. A read past a bound is refused in one
line and never held. `[board] agents_read = false` refuses every read, and a
repo's file can't turn it on (`src/config/board.rs`).

---

## 3. Session persistence & resume

spyc auto-saves your workspace **on quit** *and* re-saves a couple of seconds
after any change (a debounced, crash-sufficient autosave written atomically), so
a `SIGKILL` / crash / laptop-sleep loses at most that window — not the session.

**`spyc -r`** restores: pane tabs (each agent respawned + its *exact* conversation
resumed — claude and agy report their live conversation id as they run, so restore
replays the right one instead of guessing by spawn time, which collides when
several panes come up together), the vertical split, **and the scope registry**
(§4) — coordination survives a restart mid-merge-train. A session another spyc
is still running restores as a copy whose agents start fresh, without that
spyc's scope claims, which still belong to its live agents.

A tab whose program still runs in its jar comes back with that program,
untouched, unless another running spyc has it: then it stays there. Most other tabs start afresh: an agent resumes its conversation, and a
shell is a new shell. A tab spyc can't bring back safely stays saved and
unopened, and spyc says why.

---

## 4. Merge / scope coordination — the registry

**The problem it solves:** several agents working concurrently (across worktrees,
tabs) collide on merges — overlapping files, the `Cargo.toml` version line,
racing PRs. The `spyc-semver` merge driver already auto-resolves the *mechanical*
version-line clash; this handles the *semantic* overlap.

**The model:** each agent **declares the scope it's touching** and its **intent**;
another agent can see that and **wait** on a conflicting merge. spyc is
**advisory** — it informs and offers a wait primitive; it never blocks a merge
itself and never auto-spawns agents. The registry is **in-memory**, **session-
persisted** (survives `-r`), and a claim is **auto-released when its tab closes**,
or when spyc removes the worktree all its paths are in (`remove_worktree`,
`clean_worktree` or `W d`). A dropped `merging` claim lets a merge that waits on it
go on. A worktree removed outside spyc keeps its claims.

### MCP verbs

| Verb | What it does |
|------|--------------|
| `register_scope(paths, intent, pr?, note?)` | Claim a file set. `intent` = `editing` (informational) or `merging` (blocks others' waits). Returns `{claim_id, conflicting_merges}`. The same agent's claim of the same paths with the same intent renews its claim: the same `claim_id`, a new time, and `renewed: true`. `not_patterns` names a path that isn't read as a glob, which covers only itself, and `still_holds` says in one line which other claims the agent holds. |
| `list_scopes()` | The whole registry — who's touching what, intents, PRs. Check before you merge. A claim's intent reads `unknown` when a later spyc saved one this spyc doesn't know; it blocks no one. |
| `wait_for_scope_clear(paths, timeout_ms?)` | **Block** until no *other* owner's `merging` claim overlaps `paths`, or the timeout fires (default 5 min, hard cap 10 min). Returns `{outcome: cleared|timed_out, conflicts}`. Your own claims never block you. Your other calls are answered while it waits. Cancelling the call ends it, and so does closing the connection. One connection holds 8 waits at most. |
| `release_scope(id)` | Drop a claim (also automatic on tab close). Its id isn't given again while spyc runs, so a late release drops no other claim. |

`paths` are literal paths or globs (`src/app/*.rs`), a list or one alone as a string; overlap is checked either
direction. Braces stand for the paths they make (`src/{a,b}.rs`), and brackets are
read as the characters they are as well as a glob's, so `app/[id]/*.tsx` is on
the files of the folder `app/[id]`. Only **`merging`** claims block a wait — `editing` is purely
informational. The answer to `report_status done` ends with the same line of what
the agent still holds.

### The canonical merge-train workflow

```
register_scope(paths=[my PR's files], intent="merging", pr="#123")
wait_for_scope_clear(paths=[my PR's files])   # blocks until conflicts clear
<merge / rebase / push>
release_scope(id)
```

Concurrent agents doing this **serialize on overlap** instead of colliding and
rebasing. Non-overlapping merges proceed in parallel untouched.

### Inspecting it

- **The file under the cursor**: the status bar names the agent that claimed it
  and its tab, `claimed:claude@2`, or `c:claude@2` where the words would cut the
  path. An agent of another project is `claude@web:2`. Every agent with a claim
  on the file is named; the short form of several lists their tabs, `c:@2,@web:1`.
  A bar with no room for that leaves it out. A claim on a directory or a glob covers the files
  in it. A file claimed in one worktree is claimed in every other of the same
  repository, but a claim on a whole checkout is on that one alone, and neither
  it nor a claim on a folder is on a worktree or submodule kept inside. A name an
  agent claims from a subdirectory is looked for there and at the checkout's
  root, and one that is in both is marked on both; a new file, before it is made,
  goes by its folder. On a link, the claims on what it leads to show too. A claim
  whose agent has ended isn't shown, nor, once another agent runs in the same
  shell tab, named as that one's: a shell's agent is named only for claims made
  after the second it started in. The registry still keeps such a claim.
- **The rows of a list**: `=` at the left of a file an agent claimed, `#` where
  several did. A folder that holds a claimed file has the mark too, `#` when
  several agents claimed files in it or one file of it, so a claim can be followed
  down to its file. Only a claim that names something marks a row: the file, a folder, or
  the folder shown, which marks every row in it. One on a folder around that,
  or by a glob (`src/*.rs`, `**`), marks none, but its agent counts for `#`
  beside another's claim that names the file. In a folder claimed as a whole, a
  glob counts only for the files that are named too. The folder of a worktree or
  a submodule is marked for what is claimed in it, and not for the same file
  claimed in another worktree. The marks go with the claim, or when its
  agent ends or its tab closes. They have a column at the left of the names,
  which a claim never brings or takes, so that the list doesn't move under your
  hands: a list has it from when you open a folder or change its page, filter,
  sort or size while the project has an agent's tab or a row is claimed. A claim
  by another project's agent that lands in a list without the column is marked
  at your next such change, and the status bar names it meanwhile. A page turned
  then goes to the page beside the one you were on, cut with the column, so no
  name is passed by: the cursor may land a few rows from where the turn alone
  would put it. A turn from the last page to the first, or back, waits for the
  change after. A list under 11
  columns has none.
- **A marked directory**: the status bar says `claims inside: claude@2`, or
  `ci:claude@2` in short, for who claimed something in it, and `claimed:` for a
  claim on the directory itself. Those named are those the mark is for, so an
  agent whose glob is on a file that another's claim names is named too.
- **The entry's menu** (`.`, or a right-click), and a click on its mark, which
  opens these lines alone: under `Claimed by:` and `Claimed inside by:`, a line
  for each agent, this project's first, with the key that goes to its tab, what
  the claim is for (`merging` before `editing`, then the latest) and its age. An
  agent of another project is `web › claude`, and it and a tab past the ninth
  have no key. Below the rule, the menu `.` opens has a row for each agent under
  `Claimed by:` that drops its claims on the entry. It asks first, naming the agent
  and how many paths they hold, and says that a merge waiting on a `merging` one goes
  on. A line of an agent that ends while the menu is open goes. Under a directory's agent are up to three of the paths it
  claimed there, and how many more; one in another worktree is shown whole,
  and one behind a link as the link shows it. On a screen too short for all of
  it these lines give way, never the menu's own: first the paths go, then the
  rows that drop a claim, then the agents after the first are counted, then one line is left, `Claimed by: ^a 1
  jar_campaign and 2 more`, whose count opens `:agent registry`. A menu that
  fills the screen by itself has them in its top border, `a.rs · claimed: ^a 1
  claude +2`, or `claimed inside:` on a directory, whose name is cut for it as a
  file's is. A click there does what one on the line would, and no arrow goes
  there. A click on the mark still shows the lines.
- **`:agent registry`** — pager dump of every claim + how many agents are parked
  in a wait. While several projects are open, each claim names the project of
  the tab that owns it.
- **`:agent list`** — each agent tab with its activity dot + the scope it owns,
  in every open project, under each project's heading while several are open
  (`(no agents)` under one running only shells).

---

## 5. What's intentionally *not* here

- **No agent-drives-agent** (`read_pane` / `send_pane_keys`) — agents coordinate
  through the *registry*, not by typing into each other's terminals.
- **No streaming event feed** (`subscribe_events`) — `wait_for_scope_clear` + the
  `:agent` dumps cover the need; a continuous feed invites agents narrating at
  each other. `read_board` gives what is there when an agent asks, and tells it of nothing.
- **No cross-instance registry** — coordination is within one spyc (its shared
  socket). Agents in *separate* spyc processes don't see each other's claims.
- **No many-pane grid** — spyc is a file and agent manager, not a multiplexer.
  It does detach (`^d`) and reattach (`spyc attach`).

---

## Design history

The full P0–P3 design, alternatives, and competitive rationale (herdr/cmux/Claude
Squad) are in the archived charter:
[`docs/archive/AGENT_AWARENESS_PLAN.md`](archive/AGENT_AWARENESS_PLAN.md). Code
map: `src/app/agent_status.rs` (dots + notify + autosave settle),
`src/mcp/` + `src/mcp_cmd.rs` + `src/app/mcp.rs` (the MCP verbs + wait parking),
`src/state/scope_registry.rs` (the registry + conflict logic),
`src/agent/` (per-agent profiles + hooks + scrape rules).

### Preserve Codex user hook positions

Codex's persisted hook key includes the source, event, matcher-group index and
handler index. Removing a reporter ahead of a user handler changes the trust
lookup even when that handler's command hash is identical. spyc therefore
checks every edit to the user `hooks.json` first: a removal that would move a
user handler is refused with the file untouched (`no_codex_hook_ever_moves`),
and spyc's own handler is rewritten where it stands. Removing trailing
reporters is still allowed. spyc does not move or create hook trust records; a
manual edit must include reviewing the affected user hooks in `/hooks` after
restarting Codex.

### Interruption and process exit

A Codex or Claude `working` report survives redraws and silent tool waits until
its backstop; an agy `working` report survives while its ~100 ms braille
spinner or output keeps `last_output_at` moving and yields after 15 seconds
of pane silence.
Accepted Escape or `Ctrl-C` input retires that report so cancelled work falls
back to output timing and then idle. Enter, ordinary typing, arrows and pasted
control bytes preserve working reports. An input rejected by the PTY queue
cannot change report authority. Identified pending Codex questions retain their
existing correlated completion/new-report recovery rules.

A bare `Esc` to a Claude whose vim prompt is in INSERT mode only leaves that
mode, so it retires nothing; `Shift-Esc`, `^a Esc` and `^c` do in any mode. When
the `working` report of a turn that a hook opened runs out, the dot goes by
output, but the `Esc` guard still takes the turn for running until a newer
report, an interrupt or Claude's own `idle` or `done` (`src/pane/tabs/esc.rs`).

A closed pane retires live reports, scrape attention and pending question
recovery, and stops using output timing to drive activity. Diagnostics show
`process-exit` as the source and retain the final output timestamp. Its last received report remains in diagnostics as no longer
authoritative, and late reports are rejected rather than reviving the dot.
Non-blocked report TTLs default to five minutes and are capped at five minutes
at dispatch, including direct callers outside the MCP schema. `waiting` defaults
to, and is capped at, an hour: a CI run outlasts five minutes, and the agent
re-reports each time its work wakes it. Blocked remains latched until explicit
recovery while the pane is alive.
