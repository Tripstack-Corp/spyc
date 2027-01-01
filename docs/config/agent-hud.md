# Agent HUD — `[pane] agent_hud`

Part of [Configuring spyc](../../CONFIGURATION.md).

The native agent strip, for Codex, Claude Code and Antigravity tabs, is **on
and full by default**. To change it for good, set `agent_hud = "off"` or
`"compact"` in `~/.spycrc.toml`, or for one project in its own file under
`~/.config/spyc/projects/`; a repo's `.spycrc.toml` values are ignored.
`:agent hud off|compact|full` chooses for the
session, in every project open and every one you open after. The choice
outranks the files and holds until the next `:agent hud` or until you edit
`agent_hud` in a file, which then decides for the projects it configures.
`spyc -r` brings back what each project had. A right-click on
the strip offers the same. `:agent hud info`
(or `dump`, or a double-click on the strip) names which one is in force and
opens saveable source diagnostics, with every tool's tally.

The strip you get without asking keeps out of the way:

- The agent keeps at least 14 rows, enough for its questions. The strip is full
  from 19 pane rows, compact at 17 and 18 and gone below. In a window of 24 rows
  at the usual split there is none, and zoomed (`^a z`) it is full.
- A pane narrower than 50 columns has none.
- A tab whose agent reports nothing, with no status hooks (`:hooks on`) and no
  conversation found, has none until it does.
- A tab on another host has none, as its agent's files are there.
- Until the agent has answered once, each row says what it will hold.
- Its rule ends in `:agent hud off hides this` until you name a mode, in a file
  or with `:agent hud`, or open the strip's menu. `:hints off` hides that too.

It reads files on your disk, the ones the agent writes, only for the tab in
view. It sends nothing and changes no agent's settings. While the agent is idle
it draws only as what it shows changes: its figures dim once they are a minute
old, a plan window resets, and once a minute the time the agent has run goes on.

`"full"` named in a file or with `:agent hud` is not the same as the default:
it leaves the agent six rows, not 14, and shows in a narrow pane too.

A file of yours can't be loaded if it isn't valid TOML or its `agent_hud` is no
mode. spyc then starts on the built-in defaults, but still takes the `agent_hud`
of your other file, so a strip turned off there stays off. While spyc runs, such
a file changes nothing: each project keeps the mode it had and one you open
meanwhile takes the same. What you say with `:agent hud` meanwhile holds once the mistake
is mended, even if the mended file names another mode. If `~/.spycrc.toml` itself
has no mistake, an edit of its `agent_hud` after you said it still counts. A
project whose own file has the mistake follows that edit once you mend its file,
unless that file names a mode. A project you closed and open again follows such an
edit, as the open ones do.

Compact uses two rows below the child, under a dim rule: the activity row and
the usage row. Full adds the tools row and the mode row, for four. Every agent
shares one layout in aligned columns, described in [`DESIGN.md`](../../DESIGN.md)
under "Native agent strip". Under a mode you named, in a file or with
`:agent hud`, the child keeps at least six rows: full collapses to
compact below eleven available pane rows, and the strip and its rule hide below
nine. It follows the active live
Codex, Claude Code, or Antigravity tab, including pane zoom, vertical splits and
scrollback. Hidden panes, closed tabs and other agents have no strip or metric
subscription. An image over the whole window covers the strip and stops its
collection, but the strip keeps its rows, so the agent is told no new size. For a
Claude Code tab the strip also makes its
[dot](../AGENT_ORCHESTRATION.md#claude-codes-session-file-mends-the-dot) follow
the session file where no hook runs. The native composer and status line stay inside
the resized child.

The activity row is the tab's own dot and state, the session's UUID suffix, the
model and effort, the repository and known branch, and elapsed time, with what a
`waiting` agent waits on at its end. For a Codex tab, `req`, `turn` and `thread`
are separately reported token totals; legacy totals remain labelled and are
never added to current totals. A reported zero is different from `--`. A
`context` of `--` means current occupancy is unknown; a reported model window
and lifetime usage cannot establish a percentage. Limits may be not reported or
unsupported. A Codex tab's tools row reads `recent`: its observations are
partial, never a count of active tools or agents, and none is shown as running.
Its mode row is the approval policy and the sandbox. `hooks ✓` means events
arrived; otherwise it reads `unverified`, `restart` or `off`. `mcp ✓` counts
observed bound connections.

Collection reads the pinned rollout under the pane's captured Codex home.
Startup filename lookup is bounded and requires one matching file; missing,
ambiguous or out-of-budget lookups do not retry at idle. Toggle the strip to
retry. An exact-file watch then incrementally reads bounded complete records.
No account request or additional Codex session is opened. Samples older than
60 seconds are labelled stale; finite expiry edges can wake once. Elapsed time
updates on other events and existing activity animation, so an idle strip has
no recurring clock. Diagnostics contain source, identity, freshness and bounded
metric observations, with no prompts, reasoning text, tool arguments or output.

For a Claude Code tab, `context` is what its latest request sent, in tokens:
input plus prompt-cache reads and writes; after a compaction it reads `--` until
the next request. The transcript has no window size, so a share of the window
comes only from Claude Code itself: with spyc's statusline wrapper in place
(below), `context` is followed by Claude Code's own percentage for this
session, then `5h` and `7d`, the plan's five-hour and seven-day rate-limit
windows. Each tab shows the windows its own Claude Code last reported: tabs can
run under different accounts after a `/login` to another, and the statusline
input names none, so a tab never shows another tab's, and one that hasn't
reported yet shows none. Each window is followed by when it resets, in your
local time: `↻3:40pm` today, `↻Thu 9am` later this week, `↻Oct 22 9am` beyond that.
`agent_hud_resets = "countdown"` shows the time left instead (`↻2h05m`,
`↻3d4h`), at the cost of a redraw each time the countdown ticks over: once a
minute within a day of the reset, once an hour before that. Clock time needs
none, beyond one when a window resets. A window whose reset has passed reads
`--`, since its share belongs to the window before, until Claude Code reports
again. A share is green below 50%,
amber below 80% and red from there; nothing is shown before a report, or for an
API-key session, which has no plan windows. `out` is the output of every distinct message since the read
began, `hit` the share of input read from the prompt cache, and `compacted` the
compactions seen; all three survive a compaction. When a long transcript was
read from part-way through, these counts carry `≥` and the tools row reads
`recent`. The tools row counts every call and every failure, names what is
running with `◐`, and lists the three most called, each marked `✓` or `✗<n>` by
its own failures; the dump lists every tool, then the most recent 64 calls with
their times and outcomes. The mode row counts subagent (`Agent`) and background
calls, then, once `TodoWrite` or `TaskCreate`/`TaskUpdate` has reported one,
`todo`: completed over the total, with how many are in progress in brackets
when any are. The two tools share one three-state list; nothing is shown until
one has been used. In Code Mode, where Claude writes a script that calls its
tools and runs it as one `REPL` call, the row adds `scripts`: how many have
started, `✗` with how many threw and `◐` with how many are still running,
then `calls/script`, the tool calls each made on average. A script's own
calls count in the tools row, which says after its call count how many the
scripts made (`122 in scripts`) and names `REPL` as running while a script
is; the dump gives each tool's calls and failures in scripts. A session outside Code Mode that has run no script shows neither cell.
The dump adds how long the latest script ran and the longest. After `hooks` and `mcp`, `org` names the organization the
tab's Claude Code is logged into, cut past 32 columns, and follows a `/login`
to another organization or a logout as Claude Code saves it. It is
`oauthAccount.organizationName` in Claude Code's own config file, the only key
read from it: `.claude.json` in the tab's configuration directory when
`$CLAUDE_CONFIG_DIR` names one, else `~/.claude.json`, or a legacy
`.config.json` there, which Claude Code also prefers. A session with no
account login has no `org` cell, and neither has one whose organization's name
holds an `@`: a personal login's is named after its email address, which
`:agent hud info` still shows.

The saved login is only one of the credentials Claude Code can send requests
with, and the others outrank it. The tab's status hook runs in claude's own
environment and tells spyc which one is in use, by name and never its value;
when it isn't the login, the cell names it instead of an organization that
isn't the one billed: `auth bedrock`, `vertex`, `foundry`, `aws`,
`google cloud`, `mantle` or `gateway` for a `CLAUDE_CODE_USE_*` provider,
`auth auth token` for `ANTHROPIC_AUTH_TOKEN`, `auth oauth token` for
`CLAUDE_CODE_OAUTH_TOKEN` (a login, though maybe another account's), and
`auth key helper` for an `apiKeyHelper` in your managed, user, project or
local settings file. An `ANTHROPIC_API_KEY` reads `auth api key` once you have
said yes to it at Claude Code's prompt; one you declined, or haven't answered
yet, leaves the login in use. Claude Code records that answer under the key's
last 20 characters, which the hook compares on its side and never sends. Until
the first hook report the login is assumed, and with
`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` set the hook can't see the credentials, so
the cell reads `auth unknown`. Not followed: an `ant` CLI profile, settings
given with `--settings` or served remotely, and `managed-settings.d` files;
Claude Code's `/status` names the credential exactly. The dump's `credential`
line says what the hook last reported. Claude Code's own footer already shows
its permission mode.
Only spyc's own MCP server keeps its name in a tool label, as `spyc:`; other
servers' tools read `mcp`.

Claude Code hands those figures only to its `statusLine` command, so when claude
is wired (the first-launch `[Y/n]`, or `:hooks on claude`), spyc wraps that
command: `spyc --statusline` forwards the window size, the shares and the reset
times to its pane's spyc, then runs the command you had on the same input, so
your statusline looks as it did. With no statusline configured, spyc's prints
nothing. `:hooks off claude` puts your command back exactly, and a statusline
set later is wrapped at the next startup. Each run costs a few milliseconds and
happens only when Claude Code redraws its line, never at idle unless your
`statusLine` sets a `refreshInterval`.

The strip reads `projects/*/<session>.jsonl` in the tab's own Claude Code
configuration directory: the `$CLAUDE_CONFIG_DIR` its claude runs with, as its
status hooks report it, so a wrapper that picks a profile per folder is
followed; for a restored tab, the one it was saved with; else spyc's own,
`$CLAUDE_CONFIG_DIR` or else `~/.claude`, as spyc's environment names it at
startup. Only an absolute directory counts. The session is the one the tab's
status hooks reported, so the strip waits for the first report. Claude Code files a session under the
directory it started in, so every project is asked for that exact name, and a
session found in two projects is not guessed between. Claude Code reports its
session at startup but writes the transcript only with the first prompt, so a
transcript not found yet is looked up again on the tab's next status report.

For an Antigravity (`agy`) tab, `context` is the input plus prompt-cache-read
tokens from the latest request, or `--` after a compaction until the next
request. When `agy` is wired (or after an in-session model switch) and running
under an Orchestrator model (`Orchestrator (Carbon)`, `Orchestrator (Argon)`,
or bare `Orchestrator`), the activity row's model cell shows the active
underlying step model as `Orch → plan <model>` or `Orch → exec <model>` (or
`Orch → <model>` when the outer name names no planner), falling back to the
outer name until the first step runs; `:agent hud dump` names the outer
wrapper, the full active model and its role. When `agy` is wired (the
first-launch `[Y/n]`, or `:hooks on agy`),
spyc wraps `statusLine` in `~/.gemini/antigravity-cli/settings.json` with
`spyc --statusline` — preserving any existing command such as `agy-powerline`
or `faiz-dash`, setting `stack_with_default` when adding a bare wrapper so
`agy`'s built-in status bar stays visible, and restoring the file on
`:hooks off agy` — so the strip also shows Antigravity's own window percentage
beside `context` (tinted red once past 200k tokens), followed by the active
model's `5h` and `7d` quota windows (for an Argon model, Google AI Pro's Argon
weekly bucket as `7d`, with no `5h`; for another, that bucket as `argon` once
at least half-spent). Each quota window shows its share used and
when it resets (following `agent_hud_resets`); with
`agent_hud_resets = "countdown"`, a window burning faster than linear pace also
shows an estimated run-out time (`~…`), and `:agent hud dump` lists up to
eight buckets to two decimal places with its pace delta and run-out estimate. Next
come `hit`, the share of input read from the prompt cache, `out`, the output of
every distinct planner response since the read began, effective step-to-step
throughput (`t/s`) while fresh, and `compacted`, the compactions seen. When a
long transcript was read from part-way through, these counts carry `≥` and the
tools row reads `recent`. The tools row counts every call and failure, names
what is running with `◐`, and lists the three most called, each marked `✓` or
`✗<n>` by its own failures; spyc's own MCP calls keep `spyc:`, while other
`call_mcp_tool` servers read `mcp`. The mode row counts subagent
(`invoke_subagent`) calls as `agents`, adds `background`, `queued`, approval
mode, `sandbox` and the `agent` name when reported by `statusLine`,
followed by `hooks`, `mcp`, `plan` (the account's plan tier), and a trailer of
live running subagents (compact mode shows `subagents N`). While the agent is
`working` and a planner response in the current turn has recorded reasoning,
that row reads `thinking` and the reasoning's latest line instead, cut from the
left with `…` so the newest words stay in view. The mode row comes back when
the turn settles; a new prompt or a compaction clears the line. `^a t` pages
the session's whole thinking history. The strip reads
`~/.gemini/antigravity-cli/brain/<session>/.system_generated/logs/transcript.jsonl`
under `$HOME` as spyc's environment names it at startup, using the conversation
UUID reported by the tab's status hooks or named by `--conversation`.
