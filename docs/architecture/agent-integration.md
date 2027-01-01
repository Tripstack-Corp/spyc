# Architecture: Agent integration

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): the hosted agents: status, homes, telemetry and wiring.

## Scrape fallback: the scan ignores a live report

<!-- SPYC-TRAP: scrape-scan-ignores-live-report -->
`settle_scrape_quiet` (`app/agent_status.rs`) must not skip a dirty tab's
screen scan on the grounds that `info.reported` is `Some`. It reads like a
free optimization — a live report outranks a non-blocked scrape result in
`effective_activity`, so why pay for the screen read — and it is not, because
Codex, Claude and agy all retain semantic reports (`working`, `waiting`,
`done`) through output until expiry or a newer report, while Codex's and agy's
tool-approval prompts arrive during a live `working` report with no dedicated
hook event (`Codex`'s `PermissionRequest` also fires before automatic review).
Both rely on `codex_approval::overrides_report` to let a visible `Blocked`
scrape result temporarily override a live non-blocked report without discarding
it.

The `scrape_dirty` flag is only re-set by fresh output, which is what makes
skipping the scan behind a live report permanent rather than merely late: an
agent whose *last* output is the approval prompt it is now blocked on never
emits again, so the scan never runs. That is exactly agy's tool-approval prompt
(`PreInvocation` → `working`, draw the prompt, go silent), and the scrape is
agy's only source of `Blocked` for tool permissions. Skipping the scan while
`info.reported` is `Some` leaves the tier dead for the case it exists to serve,
and the symptom is a dot that stays on `working` until TTL expiry instead of
going red.

`scrape_step` takes `has_rules` rather than a report precisely so the pure
decision cannot express the skip. Non-blocked scrape guesses behind a live
report are still discarded so they cannot resurface stale after expiry. A tab
without detection rules returns `Skip` before any screen read.

Codex's `PermissionRequest` precedes both automatic review and a human
approval dialogue, and supplies no call id, while agy emits no hook event for
tool-execution approval. A verified command, file-edit, MCP-tool or network
approval form in Codex, or tool-permission prompt in agy, temporarily overrides
a non-blocked report. The report remains stored and resumes when the dialogue
disappears. Native question blocks and explicit agent blocks retain semantic
precedence. `codex_approval::overrides_report` is shared by activity settling
and both status diagnostics, so the dot and its explanation agree. Codex's
rules require known phrases and a complete default footer at the viewport
bottom, including native word wrapping; agy's rule scans the bottom 30
non-empty lines for its permission header and confirmation prompt. Missing
required text and other approval forms produce no guess. Codex's scan deadline
starts with the first pending repaint rather than moving with every output
event; continuous modal redraws therefore cannot postpone the scan
indefinitely. Other agents retain the trailing quiet-window debounce.

Codex's complete default async-question editor or collapsed positive question
summary supplies the same temporary attention, through `codex_questions`.
Its posting tool returns immediately, so neither that completion nor Enter alone
establishes an answer. The current native view is the signal: answering, skipping,
queuing, follow-up input or native resolution can clear it. A semantic block keeps
precedence, but the visible wait stays cached behind it because a later working or
done report need not repaint the child. Clearing the view retires only this fallback;
the latest live report resumes, and expiry still applies. Unknown/customized or
clipped footers produce no guess. No question content or answer ids are retained,
and no new hook, subscription or idle timer is introduced.

## Claude's page watch is told apart by its description

<!-- SPYC-TRAP: claude-page-watch -->
Claude Code's `Stop` payload lists in-flight work in `background_tasks`, and
spyc's reporter turns a `Stop` with any of it into `waiting`. Once a session
publishes or watches an artifact, Claude keeps a page watch open for the rest of
its life, and `Stop` lists it as an ordinary `monitor`. Claude's own task events
mark it `ambient` and its idle state skips it, but `Stop` drops the flag
(anthropics/claude-code#98816). Its presence on the page is a second such
`monitor`. So `status_hook::input` leaves out a `monitor` described as
`live updates for artifact …` (Claude Code's one template for every watch) or
`presence on artifact …`, and any entry marked `ambient`, which is the upstream
fix that issue asks for.

Load-bearing because the wording is Claude Code's, not a contract, and the
failure is silent. If it changes, every turn after a publish reads `waiting ·
1 background task` for up to an hour, and the tab never goes `done` or pings,
while the agent truthfully says nothing is running. Before treating such a
report as real background work, check the description Claude now gives its
watches. The id's prefix (`s`, a WebSocket monitor) can't stand in: a `Monitor`
the model starts on a WebSocket shares it, and that is work the turn waits on.

## agy's `working` gives way after 15 seconds of quiet

agy ends a turn only through its `Stop` hook. When that never arrives (agy
before 1.1.10, or a dropped hook) a `working` report would pulse until its
five-minute TTL. So agy's profile has a quiet window
(`AgentProfile::working_quiet_window`, 15 s): its `working` report gives way to
output timing once the pane has been silent that long. No other agent has one;
Codex's and Claude's `working` holds through silent tool waits.

The window rests on a measurement. While a turn is live, agy redraws its
spinner about every 100 ms, through thinking, tool calls and a command it has
moved to the background; `agy_live_output_gaps_while_working` found no gap over
a quarter of a second (HARNESS.md has the numbers). A visible approval prompt
can stand for minutes with no output, so it pauses the window, and the grace
restarts when the prompt is answered (`ReportedStatus::quiet_since`). Re-run the
probe before shortening the window.

## Codex telemetry is consumer-owned and bounded

`agent::codex_records::metrics` projects numeric usage and bounded mode/tool
metadata through the shared rollout identity rule. It does not retain transcript
content. `agent::codex_metrics` owns the pure reducer and the read-only collector;
the native agent HUD is its application consumer. The library's narrow collector
export lets the standalone acceptance example drive the same code.

The caller supplies the pane's captured home, pinned thread, exact rollout and
agent generation. Results match that whole binding; a closed or rebound pane
cannot accept an old snapshot. The reader checks the header and home, holds only
complete bounded records, caps initial/backlog reads, and clears state across
truncation, replacement and gaps. Cumulative token families replace samples on
their own clocks; they are never summed. Context percentage stays unknown and
unsupported limit windows remain explicit.

Collection starts only for an explicit consumer. Runtime owners hold the worker
subscription, offsets and watcher; dropping the subscription cancels it. A
bounded signal and one-slot snapshot mailbox coalesce bursts, waking a consumer
only for changed metrics/source state. Blocking receives have no idle timeout.
macOS watches exactly the file and parent through kernel vnode descriptors, so
replacement can re-arm before the first read of the new inode. Linux watches the
parent non-recursively and filters read/open events. There is no sessions-tree
scan, account access or idle polling.

## Agent image gallery

`AgentProfile::transcript_images` selects the resolver and reader format. The
gallery snapshots the pane's home/session query and resolves its path on the
image worker. A tab id and request epoch reject results from a closed or reopened
popup. It indexes metadata there, then reads and decodes one selected
attachment on that same worker pipeline. Claude entries locate a physical line
and image block. Codex entries retain their source rollout, byte offset and a
record hash, plus an API-image fallback when a local attachment has a durable
inline twin. The hash rejects a rewritten source record. A fork's entries keep
parent-file provenance and stop at each inherited branch offset.

`src/state/codex_images/` bounds the whole index by bytes and row count, in addition
to the shared per-record cap. Local files must be regular and fit the encoded
byte budget; the display worker separately limits raster allocation and dimensions.
Clipboard capture carries the tab id and draft epoch alongside the forwarded
paste key. Accepted Enter advances that epoch, and late results for submitted or
closed tabs are discarded. Pending image bytes remain in memory only.

The newest unsent image has a small preview in the pane (`app::paste_preview`),
built on the same worker as the cells it takes. ratatui's diff sends them once,
again after a clear, and writes over each when the preview goes. The one frame
that sends iTerm2 its image has no synchronized update.

## Native agent HUD

The strip is a visible consumer of `codex_metrics` for a Codex tab,
`claude_metrics` for a Claude Code tab and `agy_metrics` for an agy tab, not an
activity authority, but for what a Claude Code session file says of its turns
where no hook runs (`agent::turn_facts`). Claude's and agy's readers fill one set of types,
`agent::metrics`, whose token counts are disjoint; Codex's overlap, so it keeps
its own.
`AppState::agent_hud_said` is the mode `:agent hud` named in this run. It is given
to each open project as its `choice`, which is what a session saves, and to each
project opened after. An edit of `~/.spycrc.toml`'s own `agent_hud` clears it, with
the choice each closed project kept. The first read of that file after one that
couldn't tell its mode (`config::agent_hud::Doubt`) is no edit. A
restore finds it again where every project saved one mode, so `:upgrade` keeps it.
`AppState.pane.agent_hud` holds one bounded snapshot keyed by its feed, stable
pane id, session (Codex's pinned thread, or the session Claude Code's hooks
reported), the agent's home and a monotonic worker generation. The feed is part
of the key because a tab that changes agents keeps its pane id, and one id and
home could name either agent's files. `Runtime.agent_hud` owns the cancellable
startup worker and the exact-file subscription. `Effect::AgentHud` starts/stops it only through the
executor; `Wake::AgentHud` lands its coalesced outcome in the pre-receive drain.
Both the current visible target and full generation binding reject stale work.
Changing tabs, hiding the pane, closing it or disabling the strip clears the
Model and cancels the Runtime consumer.

Startup walks at most 65,536 directory entries through three date levels, with
bounded iterator depth and no followed directory symlinks. It requires a unique
filename match under the captured home; the metric reader verifies containment
and the header. A Claude Code transcript has no header and lives under the
directory its session started in, which the pane's cwd may have left: the lookup
reads `<home>/projects` once, within the same entry budget, and asks each project
for the exact `<session>.jsonl`, refusing a name found twice. The reader then
checks containment and every record's session. Claude Code's home comes from
spyc's environment, read once at startup, because the Model reads no environment.
No missing-source polling is armed. The existing bounded reader
handles complete records, partial writes, file replacement and truncation. HUD
state is memory-only and diagnostics expose its metric projection.

A Claude Code session's subagents (#919) write to their own files, never the
transcript: `<session>/subagents/agent-<id>.meta.json` (type, the `Agent` call,
`finished`) and `agent-<id>.jsonl`. So a Claude tab's consumer is two
subscriptions whose latest each make one update (`collector::ClaudeFeeds`). The
subagents' one is `tail::watch::Subscription::start_set`: its source names,
after each read, the paths to watch, which appear one inside another as the
first subagent starts (the session's directory, `subagents/`, each running
subagent's two files), and the worker arms each once it exists and reads again
when it arms one. On macOS that is one kqueue with a descriptor per path,
because a directory's vnode changes when an entry comes or goes and not when a
file in it grows; elsewhere a directory's watch covers its files. A metadata
file is read once per change for three keys and never its `description`; a
subagent's records are followed while it runs and for a minute after, for the
tool it runs now.

`frame_layout` carves the strip after the vertical split and before prompt
wrapping. Its child rectangle is shared by PTY resize, draw, mouse routing,
scrollback and held-grid selection. A geometry change cancels a held pane drag
without forwarding its remaining events. A fullscreen image
covers the strip and stops its collector, and the strip keeps its rows: the child
would be told a size as the image opens and its old one again as it closes.
A strip's rows are known before its program starts (`App::strip_for`), from the
agent, the mode asked for and `TabInfo::feeds_strip`, never from what has been
collected: a program started, restored or taken back from its jar has the size it
is drawn at, and is told none as figures arrive.
`ui::agent_hud` budgets grapheme widths and escapes control characters in labels.
Drawing reads cached facts and timestamps. Metric landings compare the same
visible projection the renderer uses, so hidden fields cause no repaint. One
deadline is armed for when something shown next reads otherwise (a sample goes
stale, a countdown ticks over, the agent has run another whole minute), so a strip
in view wakes the loop at most once a minute and one out of view never. Hook trust
and child input retain their existing paths.

## Process & TTY ownership

Agent panes capture only `HOME`, `CODEX_HOME` and `CLAUDE_CONFIG_DIR` immediately
before the original `exec`, after that single rc pass. Explicit per-pane home overrides are reapplied
at the same point so restore, restart and fork retain their recorded identity.
`pane::launch_env` bounds reads to 64 KiB and owns a 0600 record inside a 0700
private directory for the pane's lifetime; dropping the directory also prevents
a late-starting shell from recreating a closed pane's record. The Codex discovery
worker reads this metadata and scopes claims by home plus stable pane id. Missing
metadata stays unbound. New saves record unresolved homes explicitly and refuse
those tabs on restore; legacy saves without home fields retain their old launch
behaviour. No second interactive shell or environment dump is introduced.

A Claude tab's home is decided later and per tab (#917): its status hook runs in
claude's own environment, so the `CLAUDE_CONFIG_DIR` it reports wins, a wrapper
that sets one without `exec`-ing included; the launch record only covers the
time before the first report, and spyc's own home covers a tab that names
neither. Reading the agent process's environment from the OS is not needed and
would miss a wrapper. The record is read only where session files are read
anyway (`agent::claude_home::Lookup`), never on the draw path, so the HUD binds
the reported home or spyc's own.

## Programs reporting their own status

A program can say what it is doing with OSC 7501 (Superlogical's Program Status
Protocol: `idle`, `working`, `done`, `blocked`, `error`, `clear`), and Claude
Code, Codex and agy do ([#927](https://github.com/Tripstack-Corp/spyc/issues/927)).
The pinned libghostty-vt parses it and hands each report to a callback
(`GHOSTTY_TERMINAL_OPT_PROGRAM_STATUS`), so spyc scans no bytes of its own: a
scanner ahead of the engine would have to track every string state the engine
already tracks, and a report inside a DCS or split across reads is exactly where
two parsers disagree. While the callback is set the engine also answers the
`OSC 7501 ; ?` support query, and the reply allowlist lets that answer through.
The shell's prompt starts (OSC 133) come the same way, through
`GHOSTTY_TERMINAL_OPT_SEMANTIC_PROMPT`.

Both callbacks only buffer, into the same sink as the replies (256 events, the
oldest dropped), keeping a report's id, state, kind and app and never its title
or message: untrusted text nothing shows. The loop takes the events when it
drains the pane, and each tab keeps them as records by the rules the header
gives (`pane::tabs::program_status`): a report replaces its record, a `clear`
takes the nested ones with it, a prompt start ends `working`, `blocked` and
`idle`, and `done` and `error` stay until the user's settling keystroke. The most
urgent record ranks below a live `report_status` and above the screen scrape
(`App::effective_activity`); a tab running no agent spyc knows shows it alone.

## MCP server

**A shell tab's agent is the one in its foreground.** A moment after a shell
tab's output, `shell_agents` looks at the pty's foreground process group: at
most once a second while output streams, and never while the tab is idle. It
lists the group's members (`proc_group`: `libproc` on macOS, `/proc` on Linux)
and matches each one's argv[0], kernel name, or interpreted script against the
agents' binaries; the earliest-started match wins, and printed text plays no
part. A process mid-`exec` has its name and an empty argv, so a look that finds
one that may be the agent decides nothing and arms the next (#1733); after
`UNREAD_LOOKS` in a row the names decide, so an argv that never reads doesn't
keep an idle spyc looking. `TabInfo::running` records what it found and `TabInfo::agent()` follows
it, so the dot, reports, `^a v` and `^a F` follow the live agent. When the
agent exits, everything the tab learned about it (reports, scrape, session ids,
codex home) is dropped. `^Z` leaves it `backgrounded`, the tab reading as its
shell until `fg`; it is never `suspended`, which would swallow the keys the
shell needs. Restore and restart still bring back the launch command
(`TabInfo::launched_agent()`), so such a tab is saved as its shell, and lookups
that match a session by start time use `agent_epoch_secs()`, the agent's start
rather than the tab's spawn.

## The agents' MCP entry names no instance

<!-- SPYC-TRAP: mcp-entry-names-no-socket -->
The `spyc` entry spyc writes into an agent's MCP config must never set
`SPYC_MCP_SOCK`, or any other per-instance value, in its `env`. One file per
directory serves every spyc there. It used to pin the writer's socket, and
claude and agy give an entry's `env` precedence over their own environment, so
whichever spyc wrote last received every agent launched in that directory —
including agents the other spyc launched, whose `SPYC_PANE_ID` then matched no
tab there and left them unattributed (#22). Nothing reported it: the agent's
tools worked, against the wrong instance, and a startup-only takeover prompt
couldn't see a directory that had no config yet.

The pane's env already names the right socket, so the entry only has to let it
through. Claude and agy pass their environment to an MCP server as it is;
codex clears it to a fixed allow-list, so its entry lists in `env_vars` the names
a proxy needs (`mcp::PANE_ENV`): the spyc's socket, the pane's id and
`SPYC_JAR_SOCKET`. Without the last, codex's proxy can't follow its tab to another
spyc and, in a script's tab of a spyc run in another's pane, acts in the outer
spyc's project (#2611). The startup pass, which reaches codex only for a user
who said yes to it, adds a missing name to spyc's entry, asking nothing, and puts
`command` and `args` back when they differ from what spyc writes. It changes
nothing else in the file but in two cases: a `SPYC_JAR_SOCKET` set by hand in the entry's `env` table is taken out, as it would
name one tab's jar to every session; and `toml_edit`, as in any edit spyc makes
there, writes CRLF as LF, drops a byte order mark, adds a missing last newline and
gathers one table's dotted keys where others stood between them. A codex already
running keeps the environment it gave its proxy until it is restarted. An
org-deployed `managed-mcp.json` has always had this shape (`command` + `--mcp`, no
`env`), which is why the bug never appeared under one.
`two_spycs_in_one_directory_each_keep_their_own_agents`
(`src/mcp/tests/coexistence.rs`) holds it, against a model of each agent's env
handling as probed on 2026-09-30.

## Agent wiring in user scope

`src/wiring/` installs an agent's `spyc` MCP entry and its status hooks once,
into that agent's own user configuration (#619); nothing is written into the
directories agents run in. The first time spyc launches an agent it asks, once
for that agent, whether to wire it (`app::wiring::offer_wiring`), once no other
prompt is up, and records the answer in `state::wiring_consent`; `:hooks on|off|ask <agent>` and
`spyc --install-agents` / `--remove-agents` change it later. The install runs
on a worker, because claude's MCP entry goes through its CLI, and wakes the
loop with `Wake::Wiring`. Agents that read their hooks only at startup (codex,
agy) are flagged for a restart when an install changes their hooks. Every agent
finds a new MCP entry only as it starts, so for each tab that ran the agent as
its install landed a flash says that `^a R` restarts it, once a frame has shown
it with the tab in front (`app::wiring::restart`). It asks nothing, as the user
may be typing to the agent. The `[Y/n]` itself hands a paste and any key but its
letters on to the agent, and its answer's key, still held down, goes nowhere
(`app::key_dispatch::held_answer`). At startup
spyc refreshes every wired agent's files, so a moved or renamed spyc command is
caught up. Nothing is removed at exit: the wiring serves every spyc and every
later session. The files:

| Agent | Hooks | MCP entry |
|---|---|---|
| claude | `settings.json` in `$CLAUDE_CONFIG_DIR`, else `~/.claude` | `.claude.json` beside it, through `claude mcp add-json -s user` |
| codex | `hooks.json` in `$CODEX_HOME`, else `~/.codex` | `[mcp_servers.spyc]` in `config.toml` beside it |
| agy | `~/.gemini/config/hooks.json`, set `spyc-status` | `~/.gemini/config/mcp_config.json` |

These files hold the user's own settings, so spyc owns only content it can
recognize: a hook whose command runs `--report-status`, agy's `spyc-status`
set, and an MCP server named `spyc` whose command runs spyc. An MCP server named
`spyc` that runs anything else is someone else's, and spyc neither replaces nor
removes it; so is one in codex's `config.toml` with a `url` and no command. An install that would change nothing writes nothing, a file that
won't parse is refused untouched, and removal never deletes a file. Claude's
`.claude.json` is claude's own state file, rewritten constantly, so spyc reads it
but leaves the edit to `claude mcp`. An organization's `managed-mcp.json` takes
exclusive control of claude's MCP servers: spyc then reports the entry as
provided, or forbidden, and installs only the hooks.

codex's hooks go into `hooks.json` rather than `config.toml`, because codex
rewrites `config.toml` itself (project trust, and the `[hooks.state]` records of
which hooks the user trusted) and spyc's edits there should be as few as
possible. codex records that trust against a hook's file, event and indices,
and runs every layer's hooks without merging duplicates. So spyc rewrites its
own handler where it stands, appends one that's missing, and refuses a removal
that would shift one of the user's handlers (`no_codex_hook_ever_moves`). The
MCP entry is spliced into `config.toml` with `toml_edit`, so comments and layout
survive, and only the keys spyc needs change; `[pane] codex_mcp = false`, read
from `$HOME`'s rc alone because the entry it governs is global, keeps the entry
out. A codex pane whose shell sets its own `CODEX_HOME` reads its hooks there,
so once codex reports that home, spyc wires it too.

spyc writes nothing into a project. Versions before 2.2 wrote each agent's
wiring into every directory it ran in, and 2.2 took those copies back out; one
that predates a user's first 2.2 launch is theirs to delete (`INSTALL.md`).

Claude Code hands its plan's rate-limit windows and the context window to one
place only: the `statusLine` command's input. So claude's wiring also wraps that
command (`wiring::statusline`). The wrapper runs `spyc --statusline`, which
forwards a bounded projection (`agent::claude_statusline`: the window size,
Claude Code's own share of it, and the five-hour and seven-day percentages with
their reset times) to its pane's spyc, then runs the user's command on the same
input, so the line they see is unchanged. The user's command lives inside the
wrapper, quoted, rather than in a file of spyc's: removal restores it byte for
byte. A `settings.json` synced to a machine without spyc still runs it through
the wrapper's `command -v` guard, and one with a spyc that predates
`--statusline` runs it through the `||` fallback: that spyc fails before reading
its input, and a current one exits 0 once it has run the command, so the
command never runs twice. The forward is an internal JSON-RPC
method, `spyc/statusline`, never an MCP tool, and the server re-checks the
projection's bounds, trusting the wire no further.

<!-- SPYC-TRAP: statusline-wrapper-format -->
`wiring::statusline::unwrap` must keep recognizing every format `wrap` ever
wrote. A wrapper it can't recognize reads as the user's own command, so the
next install wraps it again, and the startup refresh adds a layer on every
launch, each one forwarding and then running the next. Change the format only
alongside a match arm for the old one, and keep `--statusline -- COMMAND`
working: a wrapper written by one spyc may be run by another; `a_wrapped_command_comes_back_exactly`
and `settings_gain_the_wrapper_once_and_lose_it_exactly` hold the current one.

<!-- SPYC-TRAP: user-config-write-through-symlink -->
A user-configuration file is written through a symlink and keeps its mode
(`wiring::file::write`). Dotfiles managers keep files like `settings.json` as
links into their repository, and spyc's usual `fs::write_atomic` renames a new
file over the path, which would replace the link with a plain file and quietly
cut the user's configuration off from that repository. It would also reset the
file to the temp file's mode. `a_linked_settings_file_stays_a_link` and
`an_edited_file_keeps_its_mode_and_a_new_one_is_readable` hold both.

<!-- SPYC-TRAP: codex-hook-ownership-is-a-command -->
## Codex hook pruning requires a reporter invocation

A flag mentioned in an unrelated hook grants no permission to remove that
handler. The user-scope `hooks.json` install and removal, with its
positional-trust check, use a conservative command matcher: a direct `spyc`
invocation
(or the caller's resolved reporter executable), a known wire status, and the
exact generated or bare legacy command shape. Quoted flags, other programs,
wrappers, extra shell actions and unknown statuses remain user content. The
matcher does not execute a command or inspect hook trust. Existing generated
reporter commands retain their bytes; changing cleanup recognition must not
force a new native hook trust decision.
