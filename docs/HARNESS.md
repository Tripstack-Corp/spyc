# Running agents in spyc — the harness guide

spyc hosts several agents in its pty pane, and each behaves differently in ways
you otherwise learn by getting bitten. This is the "what will surprise you"
document: recommended settings, what screen mode each agent uses and what that
costs you, where conversation history actually lives, and how session recovery
differs per agent.

Scope, so you know where to look for what:

- **This file** — per-agent quirks and the settings worth changing.
- [`AGENT_ORCHESTRATION.md`](AGENT_ORCHESTRATION.md) — how activity dots,
  notifications, session persistence and the merge/scope registry work.
- [`../CONFIGURATION.md`](../CONFIGURATION.md) — every setting, with syntax.
- [`KEYBINDINGS.md`](KEYBINDINGS.md) — the full keymap.

---

## spyc and your agent subscription

Anthropic and Google both limit what a subscription login (Claude Pro or Max,
Google AI Pro or Ultra) may be used with: their own agent, not a third-party
tool that takes the login and calls the model itself. Accounts have been
suspended for that. This is where spyc stands.

**spyc runs the agent's own program.** A tab runs the real `claude`, `codex`,
`agy` or `zot` as you installed it, with that program's own flags
(`--continue`, `--no-daemon` and the like). spyc is the terminal it runs in:
to the provider, it looks the same as running the agent in tmux or iTerm2.
Every request to the model comes from the agent, signed in however you signed
it in.

**spyc never uses your login.** It has no HTTP client and never contacts a
model provider. It doesn't copy, store or forward a login token or API key,
and it doesn't route an agent's traffic through itself. Two things the HUD
shows come from near your credentials, and neither leaves your machine:

- the organization name in Claude Code's config file, shown while that login
  is the one in use;
- which kind of credential a Claude Code session uses (login, API key,
  Bedrock and so on). The status hook works this out inside Claude Code's own
  process from which credential settings are present, comparing the last 20
  characters of an `ANTHROPIC_API_KEY` with the approval Claude Code recorded,
  and reports only the kind.

**spyc connects through each agent's own extension points:** the status hooks
and MCP entry in its user configuration, installed only when you say yes; the
`spyc` skill; and the session files the agent writes to disk. Everything else
reaches the agent as terminal input: your keys and pastes, and commands you
asked for, such as a restored tab's resume.

**What spyc won't add.** A feature that reads an agent's login to call its
provider, for usage numbers or anything else, or that routes an agent's model
traffic through spyc, doesn't belong in spyc.

**What to check yourself.** spyc doesn't change which account or plan an agent
uses, so your provider's terms apply as they do outside spyc. Providers revise
them often; read the current ones. The case most worth checking is `agy` on a
personal Google account.

---

## 1. Harness settings worth getting right

### Your agent's model can be pinned outside the agent

This one costs whole sessions, so it goes first. Claude Code reads
**managed settings**, which can pin a model your `/model` selection cannot
override for long:

```
/Library/Application Support/ClaudeCode/managed-settings.json    # macOS
```

Relevant keys: `model`, `availableModels`, `enforceAvailableModels`.

The failure mode is quiet. `/model` appears to work — it switches the *current*
session — but the pin reasserts itself on restart, so a long task silently
continues on a different model than you think, and nothing announces the
change except one line at the moment you switch. If a session feels
uncharacteristically weak, check the pin before concluding anything about the
model.

That file is **root-owned** (`root:admin`), so changing it needs elevation. It's
the right place to change it, though: re-selecting via `/model` after every
restart is the thing that doesn't stick.

Verify what's actually in effect:

```sh
sudo -v && python3 -c "import json;print(json.load(open('/Library/Application Support/ClaudeCode/managed-settings.json')).get('model'))"
```

### spyc settings for agent work

| Setting | Suggested | Why |
|---|---|---|
| `[mouse] capture` | `true` (default) | The wheel scrolls whatever the pointer is over, including panes whose child ignores mouse reports. Costs your terminal's native click-drag select — hold **Shift** (most terminals) or **Option/Fn** (iTerm2), or `:mouse off` for the session. |
| status hooks | `y` at each agent's first launch | Per-agent hooks let the agent *report* `working`/`blocked`/`done`, which is what makes the tab dots trustworthy instead of guesses from output timing. They live in the agent's own configuration, once for every project; `:hooks` shows each agent's answer. |
| `[notify]` | `desktop = true` | The "which agent needs me" ping. `Blocked`, or an error the agent reports, fires every enabled channel; the routine `Done` only fires channels that opt in via `*_done`. Details in [`AGENT_ORCHESTRATION.md`](AGENT_ORCHESTRATION.md). |
| `[pane] codex_daemon` | `false` (default) | spyc starts codex panes with `--no-daemon`. See "codex's shared daemon" below. |
| `[clipboard] command` | set it on WSL | No X display by default under WSL2 — point it at `clip.exe`. Alternatively `[clipboard] via = "osc52"`. |

---

## 2. Screen modes, per agent

**This is the biggest source of surprise**, because a child's screen mode changes
what scrollback, text selection *and* the wheel do — all three at once. The mouse
columns below were captured from each agent's actual init escape sequences in a
pty, not inferred.

| agent | screen | mouse reporting | wheel behavior in spyc |
|---|---|---|---|
| **claude** — `/tui fullscreen` | alternate screen (`?1049h`) | `?1000h ?1002h ?1003h ?1006h` | Forwarded verbatim — claude scrolls and selects natively. A real mouse report carries coordinates a synthesized key can't, so forwarding always wins. |
| **claude** — `/tui default` | inline, **no** scroll region | **none** | Nothing to forward and no verified scroll key, so a sustained wheel-up opens **spyc's own** captured history (`^a v`'s pager). Inline claude's completed output reaches the main buffer, so unlike codex there genuinely is a capture to show. |
| **codex** | inline, with a DECSTBM scroll region | **none** | codex discards mouse events outright, so spyc synthesizes arrows to drive its own `^T` transcript overlay. |
| **agy** | configurable; default `native terminal (inline)` | none (inline) / `ButtonMotion` (altscreen) | Inline: spyc sends **Shift+Arrow**, agy's own scroll affordance. Altscreen: agy requests motion reporting, so it scrolls natively. |
| **zot** | — | — | No transcript or scroll integration yet; treated as a plain child. |

agy's own settings UI frames the trade-off well, and it applies generally:
**altscreen** means no flicker but you must hold Shift/Option for native
selection; **inline** preserves terminal behaviour but may truncate long
conversations.

claude's own mode is `/tui`, persisted as `"tui": "default" | "fullscreen"` in
`~/.claude/settings.json` — `default` (inline) is what you get out of the box, and
an invalid value there makes claude skip the whole settings file. spyc doesn't
read that key: it branches on what the pty actually did (`?1049h` observed, and
whether the child asked for mouse reporting), which stays right when you flip the
mode mid-session.

### The consequence people hit

An **alternate-screen** agent's history never enters the terminal's main buffer,
so it is never in spyc's terminal scrollback. codex's history isn't either — its
scroll region keeps completed turns off the main buffer, so **zero** rows reach
spyc's emulator. In both cases "just scroll up" cannot work, no matter what spyc
does. Section 3 is what does work.

Ordinary text selection follows the same fork: a child that asked for mouse
reporting owns the drag, and a child that didn't gets **spyc's** selection over the
pane grid. A hosted agent is the exception (`AgentProfile::spyc_selects_drags`):
its plain drag is spyc's, so streaming output can't move the text being selected,
and a press released where it began reaches the agent as a click. **Ctrl+drag** explicitly gives spyc the gesture in either case, so text
in Codex's queued-question view can be copied even when Codex cannot select it.
Hold Ctrl on the press; releasing Ctrl mid-drag does not hand it back to the child.
spyc holds the visible grid while you drag, then copies from it on release and
resumes the live view. The child continues running throughout. See
[the selection caveats](config/mouse.md#selecting-text) for Ctrl+click behaviour.
A key, paste, wheel gesture, tab switch or layout change cancels the held drag.
Turning mouse capture off also cancels it. Shift+drag remains the host terminal's
selection gesture.

The host terminal must forward Ctrl+left events. iTerm2 requires its pointer
preference for reporting Ctrl+click to applications; Terminal.app uses the gesture
for a shortcut menu. See [the selection caveats](config/mouse.md#selecting-text)
for the preference and the host-selection fallback.

---

## 3. Scrollback: where history actually lives

`^a v` opens pane scrollback, and it picks its source rather than assuming one:

| condition | source |
|---|---|
| agent has an on-disk transcript, and it's enabled **or** the agent is alt-screen | the **transcript file** |
| alt-screen with no transcript | dead end — spyc says so rather than showing you an empty pager |
| otherwise | terminal capture |

That's `decide_scroll_source` in `src/app/pane_scroll.rs` — a pure function, if
you want to read the exact ladder.

So for codex and agy — and for claude in `/tui fullscreen` — `^a v` reads the
agent's **own transcript file**, not the screen. That's strictly better than
capture: real text, no grid or repaint artifacts, and searchable.

**Inline claude has both**, and that's the one case where the choice is real. Its
capture is genuine (its output reaches the main buffer) and holds what the
transcript never will, like whatever the shell printed before the agent started;
the transcript holds real text where the grid has repaint artifacts. So the
config gate decides which one `^a v` opens first
(`[pane] claude_transcript_scrollback`, default off = the capture; for agy
`agy_transcript_scrollback`, default on) and **`T`
swaps** — no config edit, no relaunch. The flip sticks for that tab, so `r`
reloads what you picked, and is dropped when the view closes.

The gate only applies while a capture *exists*: a pane that hasn't scrolled
anything off yet is in the same position as an alt-screen one, so it engages the
transcript too rather than showing you an empty pager.

**`Shift-PgUp`** opens the same history a page up (#66). It used to reach the program as
`CSI 5;2~`, or by the kitty protocol where the program asked for that, and nothing here
records an agent using it: codex pages its `^T` transcript with plain `PgUp`/`PgDn`, inline
agy scrolls on `Shift+Arrow` and inline claude has no scroll key. A program on the alternate
screen (claude's `/tui fullscreen`, agy's altscreen mode), or one that asked for kitty keyboard
flags or xterm's modified keys, still gets the key.

Inside either view:

- `T` — swap the source: terminal capture ⇄ agent transcript (says which one is
  missing if the pane only has one)
- `t` — toggle the agent's tool-call / tool-result lines (transcript scrollback
  only; a long tool-heavy session is much easier to read with them off)
- `l` — toggle line numbers
- `/` — search, `r` — reload
- scrolling **down past the end** leaves scroll mode and snaps back to the live
  pane — the same as `Esc`, so a flick out the bottom returns you to the agent
  instead of parking you at `[EOF]`

Transcript sources per agent live under `src/state/` (`claude_transcript.rs`,
`codex_transcript.rs`, `agy_transcript.rs`). Claude's are read from each tab's
own Claude home, the `CLAUDE_CONFIG_DIR` its status hook reports, else the one
its pane shell exported at launch, else spyc's own (`src/app/claude_home.rs`),
so two profiles in one folder never show each other's conversation. When an Antigravity step in
`transcript.jsonl` marks `content` or `tool_calls` in `truncated_fields`, spyc
hydrates it from sibling `transcript_full.jsonl`, 4 MiB at most for each stretch
of the conversation; any step left unhydrated renders its compact preview
followed by a `[truncated]` line. Both files are read from their ends, the full
one on from where the messages below left it, which `step_index` going up through
a conversation allows. Tool results and the other steps the view never shows are
told from a line's first 100 bytes (`step_index`, `source`, `type`) and passed
over unparsed. zot has none yet.

Codex scrollback accepts both legacy message/function-call events and current
`item_completed` user/agent, command and MCP items, plus custom-tool calls.
Structured content contributes text only; wire user-message instructions and
reasoning records are not conversation prose. Records with the same item/call
identity and kind appear once within a session; identical text with different
identities still appears each time. Calls and results remain separate entries,
and `t` hides both. Distinct wrapper and nested-tool identities are not guessed
to be duplicates.

**A forked codex thread's rollout holds only its own turns.** Its
`session_meta.history_base` names the parent thread and the byte offset in the
parent's rollout where the fork branched, instead of copying what came before.
So `^a v` on a fork reads its own rollout from the end, then the parent's back
from that offset, and further back for a fork of a fork
(`src/state/codex_history.rs`). Without that walk a branch would show none of
the history it was forked to keep.

**A rollout is read from its end.** Each line says what it is in its first 130
bytes or so (`type`, then `payload.type`), so the records the view never shows
are passed over unparsed: the wire's copy of each message, encrypted reasoning,
token counts and the copy of the history that a compaction writes. A record
written twice shows where it was written first. The exception is a copy that
comes long after the first, as when a command ends many turns later: it is on
the screen before the first copy has been read, so it shows where it was written
last.

---

### Output navigation

In a live Codex or agy pane, `gf`/`gF`, `J` and `^a u` Quick Select exclude
verified composer/footer rows and active approval or question dialogs (`Command`,
`File`, `File access`, `MCP`, `Pending edit`, and `Question`, whose prompt may
wrap, in `agy`, and the expanded permission editor its `ctrl+g` opens over a
command approval, just as `gf`/`gF` and `J` stop at Claude's composer box). A Codex composer needs its native input shape, blank
separation and a recognized context, Vim-mode or shortcut footer; an agy composer
needs its equal-width `─` box rules, a `>` or `❯` prompt row, and nothing below
the box but a shortcut, Vim-mode, `sandbox:` or working `esc to cancel` footer.
`agy` `1.4.7` keeps its composer on screen while a turn runs, so a draft typed
mid-turn is excluded too, and two user-turn divider rules around a reply don't
pass as a composer. Unknown/customized or clipped forms retain all
text. Shortcut help in Codex is excluded when its complete heading and close hint
are present.

Quick Select retains the printed rows' original screen coordinates. Terminal
scrollback and Codex's native transcript view use the visible historical text;
spyc's `^a v` transcript pager keeps its own navigation semantics. Full-pane
copying and mouse selection still include the visible input. These rules also
follow an agent running in a shell tab's foreground.

The Codex renderer fixtures match Codex CLI `0.162.1`
([provenance](../tests/fixtures/codex-output/README.md)); the Antigravity
viewport fixtures ([provenance](../tests/fixtures/agy-output/README.md)) are
captures of `agy` `1.4.7` through spyc's own pane, made by the ignored
`agy_live_capture_viewport_fixtures` test, except the synthetic
`approval-file.txt`. A local native-CLI
smoke test is separate from those captures and controlled-PTY regressions.

### Image attachments

`^a g` / `:images` opens the focused Claude, Codex, or Antigravity (`agy`) tab's
gallery. On macOS and Linux, spyc captures the native clipboard alongside
`Ctrl+V`; Codex also accepts `Ctrl+Alt+V` and `agy` accepts `Alt+V` on terminals
that forward them (`agy` `1.4.7`'s composer image-paste binding is `Ctrl+V`, with
`Alt+V` documented in the binary as a Windows fallback when `Ctrl+V` is
intercepted, which spyc honours on macOS and Linux as well). The
original key reaches the agent. Pending captures appear before submission and
clear on accepted Enter; a slow clipboard result from that draft cannot reappear
afterwards. The newest shows as a small preview above the agent's prompt, which
`output_len` finds; where it can't, the pane's lowest eight rows stay free. The
setting `[pane] preview_pasted_images = false` disables capture and preview.

In a tab on another host the key would have the agent read that host's clipboard.
So spyc holds the key back, sends the image there and pastes the file's path, as a
bracketed paste of the path alone, with no space or quote in it
([what the user sees](features/pane.md#paste-an-image-to-an-agent-on-a-host)). What
an agent makes of such a path is its own affair, and hasn't been checked against a
live one: the tests use a stand-in that records its input. An agent that attaches a
pasted image path reads the file then or as the message is sent. For any other the
path is text in the message, which it can open as a file. The file ends in `.png`
and is one. It lasts until the tab closes, its program is started again, the link drops
or enough later ones have come.

No path goes to an agent that asks something, by its last report or by the screen
rules below for Codex and `agy`, nor to a program that hasn't asked for paste marks:
unmarked, its letters are keys, and `y` and `p` allow a command in Codex's approval
(`tests/fixtures/codex-approval-exec.txt`). Claude Code has no screen rule, so without
spyc's hooks on the host its question isn't seen, and the path goes to it as a marked
paste. What each agent's question makes of a marked paste is unchecked too.

Antigravity attachments come from `USER_INPUT` `media` entries in the session's
`transcript.jsonl`, reading their on-disk image files when opened. Codex
attachments come from current `item_completed` user inputs, legacy
`user_message` events and user API messages. The gallery honours the pane's
effective `CODEX_HOME` and pinned session. Resolution and indexing run off the UI
thread, and a closed gallery cannot install an old result after reopening. The
reader follows fork ancestry through each
branch offset. Local paths resolve against the rollout's recorded cwd; inline
image data remains readable after a temporary local image has disappeared.
Remote URLs and opaque file ids are not fetched. Missing or malformed bytes give
an error when opened.

The index holds metadata, with a 32 MiB record limit, a 256 MiB scan budget and
4,096 rows across the ancestry chain. Skipped records and reached limits are
logged. Opening an image reads only its source record or local file, caps encoded
bytes at 64 MiB, and applies a separate 256 MiB decode allocation budget and
16,384-pixel width/height limits.

The Codex paste bindings and record shapes were checked against the installed
release's
[keymap](https://github.com/openai/codex/blob/rust-v0.162.1/codex-rs/tui/src/keymap.rs),
[user inputs](https://github.com/openai/codex/blob/rust-v0.162.1/codex-rs/protocol/src/user_input.rs)
and [rollout policy](https://github.com/openai/codex/blob/rust-v0.162.1/codex-rs/rollout/src/policy.rs);
the Antigravity (`agy` `1.4.7`) paste bindings (`Ctrl+V` / `Alt+V`) were
checked against the installed `~/.local/bin/agy` binary's keymap strings
(`Paste`, `ctrl+v`) and its `1.0.15` release note ("Added `alt+v` as an
alternative paste shortcut on Windows to resolve issues where ctrl+v is
intercepted by the terminal emulator"; spyc captures `Alt+V` on macOS and Linux
as well), and the `USER_INPUT.media` transcript
schema was checked against live
`<appDataDir>/brain/<conversation-id>/.system_generated/logs/transcript.jsonl`
sessions.
Native clipboard and terminal graphics still need a local smoke test on each
platform; fixture coverage does not establish that acceptance.

---

## 4. Session recovery, per agent

`spyc -r` restores tabs, agent conversations and the vsplit. **How** each agent
resumes differs, and the differences leak. A tab whose program still runs in
its jar comes back as it was, nothing typed or resumed, unless another running
spyc has it: then it stays there. The table is for a tab
whose program has ended, or ran outside a jar. A shell tab that was running an
agent restores as its shell: restore relaunches a tab's command, and a
conversation started inside a shell isn't the shell's to resume.

| agent | resume mechanism |
|---|---|
| **claude** | spyc spawns fresh, then **types `/resume <id>` into stdin** once the banner settles. The `--resume` CLI flag has a mount-crash regression, so the stdin route is deliberate, not a workaround for convenience. |
| **codex** | baked into the spawn command — `codex resume <uuid>`. The uuid comes from the tab's *pinned* rollout ([how spyc tells](#which-rollout-is-a-codex-tabs)), not from codex's exit banner, so a tab that was still running at quit resumes exactly too. With no uuid it starts fresh and says so: `--last`, the directory's last conversation, may be another tab's. `/resume` in codex, or `codex resume`, picks one. |
| **agy** | baked into the spawn command — `--conversation <uuid>` for the conversation pinned to the tab: the one its status hook reported, or the one a `--conversation` launch named. With no pin, or a conversation agy never wrote, the tab restores as a fresh `agy`: `--continue` would resume the workspace's newest conversation, which another tab may own. |
| **zot** | the session its command names, by `-s NAME` or `--session PATH`. zot tells spyc no session of its own, so any other tab starts fresh and says so: `--continue`, the directory's last session, may be another tab's. `/sessions` in zot, or `zot --resume`, picks one. |

A command you write with `codex resume --last` or `zot --continue` runs as
written the first time. A later restore or `^a R` leaves that out: codex goes
back to the conversation spyc has matched to its tab since, if it has, and zot
starts fresh. When spyc can't rebuild a line with `--last`, one with an option it
doesn't know say, a restore keeps the tab unopened and `^a R` starts nothing. A
wrapper's command (`[[pane.tab]] agent`) always runs as you wrote it.

A claude, agy or zot tab whose command gives it a prompt or runs it once, with
no conversation spyc knows to be its own, isn't started: `^a R` starts it
([restoring a session](features/projects.md)). A claude or agy tab that goes
back to its own conversation, by a restore or `^a R`, is started without the
prompt its command gave. What each agent's options take is listed in
`src/agent/options.rs`, from the agent's own help: a word after an option that
isn't there may be a prompt, so it holds the tab.

Codex's launch home is captured after the pane shell loads its rc, including
inherited and runtime `:setenv` values. Explicit per-pane home overrides are
reapplied after rc loading. `CODEX_HOME` selects it, with
`$HOME/.codex` as the default. Save/restore, restart and fork retain that home
instead of reading the current spyc environment. Older saves without a home
inherit the new launch environment. A tab saved before its home was captured
is taken back while its jar runs, and spyc then reads the home from the running
codex; once that jar has gone the tab stays unopened and says why. Fork and
restart also wait
for a known home. Rollout readers use an exact pinned or explicit resume id; a missing session tree or rollout produces a diagnostic and
returns to the live pane. Spawn-ordered discovery claims within each home;
simultaneous same-cwd launches and ambiguous unnamed resumes wait for explicit
hook ids.

### Forking a tab (`^a F`)

| agent | fork |
|---|---|
| **claude** | a new tab running `claude --resume <id> --fork-session`. That's the `--resume` flag restore avoids, because the typed `/resume` has no fork form; on claude 2.1.284 it mounts cleanly with a long conversation behind it. The branch writes nothing to disk until its first prompt, and its first hook report carries the branch's own session id, not the parent's. |
| **codex** | a new tab running `codex fork <uuid>`. The branch writes its rollout straight away, with a new id and a start time at the fork, so spyc pins it like any fresh codex tab. |
| **agy**, **zot** | none. Each can resume a conversation but not branch it, and two tabs on one conversation would be two clients of one session, not a fork. `^a F` says so and opens nothing. |

A branch starts in the directory its parent was started in, where each agent
looks its session up, whatever directory the pane has wandered to since. A
tab running anything else has no conversation, so its fork is a copy of its
command, opened at the tab's live cwd.

### The codex quirk that confuses everyone

**Activity diagnostics distinguish setup from execution.** `:activity dump`
shows the last received semantic report, hook-file marker presence, whether
hooks existed at launch, and known config changes that require a restart.
An MCP connection or hook file alone does not prove hooks ran. After first
consenting to spyc's hooks, restart Codex and review `/hooks` and project trust.
New/changed hooks need review; spyc does not authorize them for you. Codex and
Claude reports survive redraws and quiet tool waits until TTL expiry or a newer
report. agy's `working` report gives way to output timing after 15 seconds of
pane silence, and its `idle`, `waiting`, `done` and `blocked` hold to TTL or
settlement. Codex cancellation reports `idle` through
`Interrupt`. Without a live report, timing-only `idle` means silence, not
confirmed completion.

**agy's quiet window rests on a probe.** `agy_live_output_gaps_while_working`
(`src/app/harness_tests/agy_live.rs`, run by hand) drives agy in a spyc pane and
records the longest stretch without output while a turn runs. On agy `1.4.7`,
2026-10-24:

| Turn | Length | Longest gap |
|---|---|---|
| `sleep 40`, agy choosing its own wait | 26.5 s | 0.23 s |
| `sleep 40`, backgrounded after 2 s | 31.6 s | 0.13 s |
| a long think | 109.2 s | 0.14 s |

agy moves a long command to the background (the first `sleep 40` after about
17 s), its footer counting `1 task(s)`, and can end the turn while the task
runs. Until the turn ends, its spinner redraws about every 100 ms, so 15 seconds
of silence means the turn ended without `Stop`. Re-run the probe after an agy
release that changes its spinner.

**So does Claude Code's long turn.** A Claude `working` report runs out after
five minutes, and what Claude says about itself (OSC 7501) carries the dot from
there. Claude Code `2.1.355` in a pty, its API answered by a local stand-in,
2026-12-24:

| What it did | OSC 7501 | Hooks |
|---|---|---|
| a `sleep 330` in one turn | `working` as it starts, `done` as it ends, nothing between | `UserPromptSubmit`, `Stop` |
| `Esc` during a tool | `idle` | none |
| background work ends and wakes it | `working` | `UserPromptSubmit` |
| a scheduled prompt wakes it | `working` | `UserPromptSubmit` |
| the woken turn's first request fails | `error` | `UserPromptSubmit`, then `StopFailure` |

No hook runs either as a queued prompt's own turn starts (its
`UserPromptSubmit` runs as it is queued, naming the turn at work), nor when a
question is answered or refused. The recorded sessions
(`tests/fixtures/claude.md`) show both. The session file has a line for each,
which mends the dot while the strip follows it:
[what it mends](AGENT_ORCHESTRATION.md#claude-codes-session-file-mends-the-dot).

Its spinner redrew at least every 1.5 seconds throughout, with
`prefersReducedMotion` on as well. A spyc that takes a running tab back (a
restore, an upgrade) has not seen the turn's `working`, so until the next one the
dot follows that output.

The dump includes up to eight reported hook-event summaries per pane. Event,
tool and available turn/call ids help diagnose permission transitions without
copying command arguments or conversation content. Metadata is unverified and
does not change the configured status. Older reporter binaries still report
status but omit event metadata: for a local test build, put its directory first
on `PATH` before launching spyc so hooks invoking `spyc` use that build too.
The pane's interactive shell can reorder `PATH` during startup. If reports
arrive without metadata, check which `spyc` that shell resolves; launching the
test with `SHELL=/bin/sh` can preserve the test directory's precedence without
editing shell configuration. This temporarily changes the pane launch shell,
not the user's permanent shell settings.
`--status-trace` records sanitized summaries, not raw hook payloads.

**Restore and fork retain Codex's launch settings**, including model, profile,
sandbox, approval policy, working directory, repeated config overrides and
extra writable directories. General options on either side of `resume` or
`fork` are preserved, with their quoting and shell expansions intact. Only the
old subcommand, selector and picker switches are removed; the captured session
id supplies the new selector. An option value such as `resume` is not mistaken
for a subcommand, and a fork's parent id is never pinned as its own conversation.

Automatic reconstruction supports a bare or path-qualified `codex` executable
and recognized interactive options. Shell operators, substitutions, wrappers,
unknown options, repeated singleton options, initial prompts and initial image
inputs require a manual reopen rather than a guessed launch or replayed input.
A refused fork opens nothing. Restore preflights every tab and opens supported
tabs while keeping refused or unspawned entries saved verbatim. A refused tab
whose jar still runs is taken back from it, and nothing is started. The selected
tab follows its saved identity; if it cannot open, the next supported tab is
selected, falling back to the previous one. Session info (`Space s` from the
file list, `^a Space s` from a pane) lists unopened tabs and their reasons.
Autosave and quit preserve those entries for a later retry, including when all
live panes have been closed. If every saved tab is refused, the current tabs
and session identity stay intact.

### Which rollout is a codex tab's

**A resumed codex session appends to its original rollout file and leaves
`session_meta` frozen at the original creation time.** So a rollout created a
month ago can be the live one, and its recorded start time tells you nothing
about which session is current — only the file's mtime does.

That is why identifying "which rollout belongs to this pane" is genuinely hard,
and why two codex panes in the same directory is the case that breaks it. See
**#230**. codex's status hooks, once you trust them in codex, tell spyc a tab's
session, and so does a `codex resume <uuid>` command.

**For any other tab, spyc asks the system which codex has the rollout open for
writing**. This rests on codex keeping the rollout it is in open. Its recorder does,
by its source at 0.180 (`codex-rs/rollout/src/recorder.rs`): it keeps the file once
it has made or resumed one, and closes it at no idle time. When `/new` closes the old
one hasn't been looked at, nor has a running codex been watched. A process in
front on the tab's own terminal is the tab's, be codex behind a wrapper or typed
into a shell. So is one on a terminal that a program in front there made, as
`script` does. A job in the background of the tab, such as a `codex exec`
started with `&`, isn't. A rollout open on any other terminal, in another spyc's
tab or outside spyc, is given to no tab here, nor is one that a tab went to by
`/new`. That stays so once it is closed: only a tab that opens it itself is
given it then. No clock comes into it. spyc asks only while a tab waits, and
only about rollouts in its directory written since it started. A codex on its
shared server has no terminal, and says nothing by this. In `tmux` it is on a
terminal of the tmux server's, so a tab that runs `tmux` is given nothing.

Of a rollout that spyc never saw open, as where its codex ended before spyc
looked, spyc has only the times, and it uses one only where it can be one tab's:

- **A rollout begun while a tab ran** is that tab's when no other codex tab
  there, open or since closed, could have begun it. A tab already in a session
  is taken to stay in it. So codex tabs opened one at a time, each given its
  first prompt before the next opens, each get their own. Two that wait side by
  side get none.
- **A rollout written again since a tab started** is that tab's, however you
  opened it, when no other codex tab was there at that write, the rollout is the
  only one that fits and none was begun there meanwhile. That is how spyc
  follows `/resume` and `codex resume --last`, also into the session of a tab
  you have closed, and a first prompt in a tab taken back from its jar. While
  another tab may have written the older rollout, the tab gets none, and no later
  rollout either.
- **A rollout begun as a tab's codex started**, before `^d`, `:upgrade` or a
  crash, whose file was made after spyc took the tab back from its jar, is that
  tab's too. codex notes a session's start as it starts itself, and makes the
  file at the first prompt. spyc goes by it only within two seconds of the
  program's start, and only when no other codex tab there started in the same
  seconds, or started earlier and still waits. A codex that takes longer to start, behind a slow shell rc for one,
  gets none, and neither does one whose file system doesn't say when a file was
  made. On Linux it gives none either while the clock has been set, back or
  forward, since the first spyc of this boot started.
- **A codex in another spyc's tab** in the same directory, as after `:detach
  tab` or `:detach project`, counts too, from that session's saved file. Its
  session is given to no tab here. A tab taken back from its jar beside one gets
  only the rollout begun as its own codex started: anything else written there
  may be either's. Used first by `/resume`, or by a codex that took longer than
  two seconds to start, it gets none.
- **A sub-agent's rollout**, from `/review` for one, is no tab's, and neither is
  one codex begins for itself. codex says so in the first line.

**A tab with no session known starts fresh at the next restore and says so.**
A wrong session would be worse. `:why-status` says so of a codex tab while its
session isn't known. Trust the hooks to avoid all of this.

What the times can't show, where the codex has ended or closed the rollout
before spyc looked, or runs on its shared server (#2736):

- **A codex in a terminal in the same directory.** While just one of your tabs
  there has no session yet, one that codex begins, or an older one it goes on
  in, looks like the tab's, and the tab keeps it after its own first prompt. In a copied session, spyc leaves out the sessions the copy's
  record names as the original's. It can't leave out one the record doesn't
  name, such as one the original began later.
- **A `/new`, or a second `/resume`, in a tab without hooks.** spyc keeps the
  first session it matched to the tab, and may take the new one for a waiting
  tab's. So may a tab you open yourself while a codex in another spyc does the
  same.
- **What another spyc has yet to save.** Its file is a couple of seconds behind.
- **A codex started in a shell tab.** spyc doesn't look for its program once it
  has left, so its session is given to no other tab.

If a hook later names a session spyc had matched to another tab, the other tab
gives it up.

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
remains a separate acceptance case.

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

For an async-attention test, stay in Default mode and ask Codex to post two
`request_user_input_async` questions, then continue with a quiet `sleep 30`.
While the complete question view is visible, check the red dot and
`awaiting async question answer` in `:why-status`. Collapse and reopen the default
question editor; answer or skip one question and check the remaining one still
needs attention. After the last native view clears, the latest live semantic
status resumes. Repeat in two tabs: clearing one leaves the other waiting.
A customized/clipped editor or native auto-resolution is a separate case; no
semantic answer claim is made from a disappearing view.

The controlled terminal replay uses exact-version fixtures and pane-bound MCP
reports, not native Codex or hook trust:

```sh
python3 scripts/codex-async-question-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-async-question-run
```

It checks expanded/collapsed views, a semantic report transition without a child
repaint, two-pane isolation, restoration of working/done and zero idle draws.
Every run uses a new named Ghostty session and private home/state, closes only
that session, and saves the binary hash, captures and result.

For a native-hook test, restart Codex after any restart-needed diagnostic and
review the new hooks in `/hooks`. Enter `/plan` as an actual CLI slash command
before asking for the diagnostic question. Confirm that `:activity dump` records
`PreToolUse` for `request_user_input` while waiting, then a matching `PostToolUse`
after answering. An async question call does not exercise this transition.

### Automate Codex attention smoke tests

`scripts/codex-tui-smoke.py` drives the installed Microsoft `tui-test` CLI with
its Ghostty backend. It creates a dedicated named session, launches the supplied
spyc binary, opens a real Codex pane and captures the UI and `:activity dump`.
The driver stays alive while its daemon runs because tool runners can reap
detached descendants when their launching command exits. It closes only its
own session. The output directory must be new for each run.

```sh
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-question-run
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-approval-run --scenario approval
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-mixed-run --scenario mixed
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-auto-run --scenario auto
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-parallel-run --scenario parallel
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-edit-run --scenario edit
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-edit-decline-run --scenario edit_decline
python3 scripts/codex-tui-smoke.py --binary /absolute/path/to/spyc --output /tmp/spyc-codex-edit-dismiss-run --scenario edit_dismiss
```

The question scenario selects Plan mode and asserts blocked while the native
question is open, a single matching start/completion pair, authoritative working
after the answer and during `sleep 30`, then a single Stop reporting done.
Final text and the Stop reporter are asynchronous, so it waits for both. Checks
read the current viewport rather than stale scrollback. The binary hash, step
log, captures, extracted dumps, recording and result are saved beside each run.

The approval scenario uses a test-only CLI invocation with user-reviewed
approvals and a read-only sandbox. It approves only the displayed `sleep 30`
command once, verifies the visible-dialogue fallback and retained working
report after Enter, then done. This does not claim correlated semantic
permission completion. The mixed scenario
first approves the displayed `sleep 1` once, then answers a native question in
the same turn. It checks matching completion, authoritative working during
`sleep 30` and done. It catches stale approval state poisoning question recovery.
The driver waits for diagnostic text to render before submitting it, preventing
Codex's paste-burst handling from leaving a long prompt in the composer.
The auto scenario requests the same harmless sleep under automatic review,
presses no approval key, and checks that the permission observation cannot
latch blocked. The parallel scenario opens two Codex panes in one worktree,
holds both native questions open, answers the second first, then the first.
It checks distinct pane/session/turn/call identities, matching completions,
quiet working and done without recovering the unanswered pane.
The edit scenarios request one marker file inside their own output directory.
They verify blocked before any write, then approve once, choose decline, or
dismiss with Esc. Approval checks retained working during a quiet sleep and
done; decline/dismissal checks a lifecycle end and that no file was written.
No persistent approval is selected.
None of the scenarios approves hook trust or changes trust records. Hooks
must already be trusted; fresh onboarding is a separate manual acceptance case. These real-model smoke
tests run on demand rather than in CI.

`scripts/codex-hook-readiness-smoke.py --output /tmp/spyc-codex-fresh-run`
creates a temporary project and empty `CODEX_HOME`, then reads `hooks/list`
without starting a turn or approving trust. It verifies that project hook
declarations remain unavailable and Codex explains the untrusted-project
gate. This negative discovery case does not establish trusted hook execution;
the full onboarding flow remains a separate acceptance case.

### Codex approval UI checks without hook trust changes

`scripts/codex-approval-ui-smoke.py` exercises native command, file-edit and
single-field MCP tool approval forms. It skips update notices and hook-review
prompts with Esc, then waits for a stable composer. It never approves hook trust.
Its `command` case uses a harmless sleep; `edit` requests an exact patch;
`mcp` approves once and `mcp_decline` selects Cancel. A model choosing a shell
command instead of `apply_patch` does not exercise the file-edit case. The disposable MCP server writes one marker inside the new
output directory only after approval. No persistent approval is selected.

```sh
python3 scripts/codex-approval-ui-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario command --cols 40 --output /tmp/spyc-command-ui
python3 scripts/codex-approval-ui-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario mcp --output /tmp/spyc-mcp-ui
```

Each case holds the modal for six seconds, checks the blocked scrape source,
answers, and checks that the scrape clears. Width, exact binary hash, CLI version,
recordings, captures and results are retained. These are UI checks, not evidence
of hook delivery or retained semantic working. Use `codex-tui-smoke.py` with
user-reviewed hooks for native question and quiet semantic recovery acceptance.
Fixture provenance is recorded in `tests/fixtures/codex-approvals.md`.

### Replay large hook payloads through the reporter and host

`scripts/codex-hook-payload-smoke.py` uses a controlled Codex-profile PTY child
and the supplied spyc binary for both the host and one-shot reporter. Native
normalized event metadata is combined with synthetic 256 KiB content before the
correlation fields. Fixture provenance is in
`tests/fixtures/codex-hook-metadata.md`; these are not raw hook captures.

```sh
python3 scripts/codex-hook-payload-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario permission --output /tmp/spyc-hook-permission
python3 scripts/codex-hook-payload-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario question --output /tmp/spyc-hook-question
python3 scripts/codex-hook-payload-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario preblocked_question --output /tmp/spyc-hook-preblocked
python3 scripts/codex-hook-payload-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario blocked_during_question --output /tmp/spyc-hook-independent
```

The permission case checks that an observed request during automatic review
cannot replace the working report without a human dialogue. The question case
holds blocked through silence, Enter without completion and a wrong-call
completion; a matching completion restores authoritative working through a
quiet wait, followed by Stop/done. Two variants also send ordinary agent reports
through the actual pane-bound MCP proxy: `preblocked_question` checks recovery
when the agent reported blocked before asking, with no intervening pane input;
`blocked_during_question` checks that a later independent block remains red
through matching completion and silence, then accepts a newer working report.
Content reaches neither reports nor traces.
The real reporter integration tests run in `make check`; these TUI replays run
on demand and retain hashes, recordings, captures and results. Each uses its own
temporary project with hook installation disabled and closes only its named
session. They require no model call or hook trust, and do not establish native
CLI execution or fresh onboarding acceptance.

### Native Codex HUD checks

`full` is the default; try `:agent hud compact` and `off` too. The strip follows
the active live Codex tab and leaves its native composer within the resized
child. [Configuration and source semantics](config/agent-hud.md#agent-hud--pane-agent_hud)
explain unknown values, freshness and the home-only preference.

For a local acceptance round:

1. Open two native Codex tabs at the same working directory. Check that their
   session suffixes differ and their request/thread values follow the active
   tab. Repeat with two captured Codex homes; a tab never inherits the other
   home's metrics. Resume/fork should acquire their own pinned identity.
2. Try compact/full/off, narrow and short frames, pane zoom, both status positions,
   preview/second columns, top pagers and lower scrollback. Full collapses to two
   rows before hiding; a mode named leaves six child rows, the default 14. Check Unicode
   repository/branch labels and monochrome attention.
3. Type, paste, use the native question/composer and click in the child. HUD rows
   never send mouse input to it. Start a drag and change the strip: the pane keeps
   its rect until the release. Resize the terminal instead: the held grid cancels
   and its drag/release tail stays consumed.
4. Hide/close the pane, change to a different agent or open a fullscreen image.
   Collection stops, and the image tells the agent no new size; returning creates a fresh generation. `:agent hud info`
   reports the pinned home/thread, availability and per-source freshness. A
   missing or ambiguous bounded lookup needs a strip toggle to retry.
5. Leave a completed tab quiet after finite freshness expiry. Use `:activity` to check
   zero idle draws and compare collector work in two diagnostic dumps. The
   elapsed-minute label does not introduce a recurring idle clock.

Real PTY integration tests cover shared geometry, child input, mouse tails,
consumer cancellation and same-directory/home isolation with synthetic children.
They do not establish native CLI or fresh hook-trust acceptance.

### Claude Code HUD checks

The same strip follows a Claude Code tab once its status hooks report a session;
until then its rows say what they will hold, or `awaiting metrics` under a mode you named.
For a local round:

1. Open two Claude Code tabs at the same working directory. Their session
   suffixes, context and session totals follow the active tab.
2. Run `/compact`. `context` reads `--` until the next request, and `out`,
   `hit` and the compaction count survive it.
3. Start a background command, end the turn, and check the activity row reads
   `○ waiting` with what it waits on at its end.
4. Check the columns: every row's cells start at the same x, at any pane width,
   and cells drop whole from the right as the pane narrows.
5. With claude wired, send a message: `context` gains a percentage and `5h` /
   `7d` follow it, matching Claude Code's own statusline; a second Claude tab
   shows its plan windows once its own Claude Code has reported them.
   `:agent hud dump` names their reset times.
6. Ask me to track work with `TodoWrite`, or run a task through
   `TaskCreate`/`TaskUpdate`: the mode row gains a `todo` cell, completed over
   total, with the in-progress count in brackets while any are active. It
   disappears again on a tab that's used neither.
7. `/clear` or `/resume` changes the reported session, and the strip starts a
   fresh generation on the new transcript. `:agent hud info` names each field's
   transcript record and its freshness.

### Duplicate Codex hook sources

codex runs the hooks of every layer it loads, user and project alike, without
merging duplicates. spyc's hooks live in `$CODEX_HOME/hooks.json`, so a project
`.codex/config.toml` or `.codex/hooks.json` that a spyc before 2.2 wrote them
into reports each event a second time. 2.2 took those copies out; delete one
that remains by hand (`INSTALL.md`). The user-scope hooks need one approval in
codex's `/hooks`, and then apply in every project, trusted or not.

Codex identifies an owned handler by a direct `spyc` invocation (or the
currently resolved reporter executable), a known wire status and the generated
command shape, including its optional trace flag and fail-soft tail. Bare
invocations from older versions are also recognized. Quoted flags, other
programs, wrappers, unknown statuses and extra shell actions are preserved. A
non-command handler is never pruned. This check does not change generated hook
commands or trust records.

Removing a spyc reporter before a user hook can change Codex's positional trust
key and silently disable that user hook, so spyc refuses such a removal in the
user `hooks.json`; the declarations stay, and the refusal names the reason. Its own handlers never move: an install rewrites a
handler where it stands. A running CLI keeps the definitions it started with, so
restart Codex after a change and review `/hooks`; nothing spyc does approves a
hook or infers that a pending question or permission request was answered.

### codex's shared daemon

**Recent codex (seen on 0.158.0) runs sessions on one shared background server,
`codex app-server --managed-daemon`, started by the first codex you launch.**
That server spawns every session's MCP servers and hooks, and gives them its
own environment, not the environment of the codex in the tab. spyc's status
hooks and MCP proxy find their spyc and their tab through `SPYC_MCP_SOCK` and
`SPYC_PANE_ID` in the pane's env, so on the shared server they all get the
values of whichever pane happened to start it, which would send reports to a
spyc that has since exited, or light the wrong tab's dot. So both check: a
`spyc --report-status` or `spyc --mcp` with `codex app-server …
--managed-daemon` among its ancestors doesn't trust the `SPYC_PANE_ID` it
inherited. The reporter stays silent and the proxy connects unattributed, so a
session on the shared server gets an output-timing dot rather than another
tab's. The proxy doesn't trust the inherited socket either, since it can belong
to another spyc: the server starts a session's MCP servers in that session's
directory, and the proxy connects to the spyc rooted there; spyc can't tell
whether it launched that session, so it treats it as one it may have. With two
spycs rooted at the same directory, either may answer. A codex started outside
spyc and not on the shared server gets no spyc tools.

spyc starts codex panes with `--no-daemon` (added after the program, the tab
keeps what you typed). `[pane] codex_daemon = true` turns that off, at the cost
of the dots and MCP attribution. A codex typed into a shell tab is the user's
command, so spyc can't add the flag: it still shows as codex with an
output-timing dot, and `:why-status` says to start it with `codex --no-daemon`
for hook status. That is a trade, not a fix: a session run that way isn't on
the shared server, so `codex agents` and `codex queue` can't reach it, which is
also what `[pane] codex_daemon = true` gives back to direct codex tabs. A codex
started outside spyc is unaffected either way.

### Claude Code's background sessions

Claude Code can host a session in its own background process, which outlives
the tab and the spyc that launched it. After `spyc -r` the restored tab shows
the same conversation, but the agent process, its MCP proxy and its hooks keep
the `SPYC_MCP_SOCK` and `SPYC_PANE_ID` they started with. The restored tab
takes back its saved pane id, and the proxy and the status hook fall back to
the live spyc rooted above the agent when the named socket is gone, so the dot
and MCP attribution carry on. A save from before spyc recorded pane ids
restores with fresh ones: until that agent restarts, its hooks and its
`report_status` name a tab that is gone, and spyc refuses them rather than
show them on another tab.

### The autosave window

Beyond the save on quit, spyc keeps a debounced crash-sufficient autosave —
**2 seconds** after any tab/cwd/vsplit/geometry change
(`AUTOSAVE_DEBOUNCE`, `src/app/session.rs`), written off the loop. A `SIGKILL` therefore loses at most
that window, not everything since launch. It's armed only while dirty, so an
idle spyc still does no work.

---

## 5. Multiple spyc instances

Instances coexist — the MCP server uses a **PID-scoped** Unix socket
(`~/.local/state/spyc/mcp-<pid>.sock`), and an agent's config entry names no
instance, so every agent reaches the spyc that launched it.

The thing that genuinely breaks is **concurrent agents of the same kind in the
same directory**, because that's what makes session resolution ambiguous — same
cwd, same agent, and the on-disk signals stop distinguishing them (see #230).
If you're comparing two codex sessions side by side, expect that to be the
sharp edge, and prefer distinct worktrees.

---

## 6. Quick reference

| Want | Do |
|---|---|
| See agent history that isn't on screen | `^a v` (reads the transcript, not the screen) |
| Hide tool-call noise in that view | `t` |
| Find out why a dot isn't red | `:why-status` (active tab), `:activity dump` (all panes) |
| Reclaim native text selection | hold Shift (or Option/Fn on iTerm2), or `:mouse off` |
| Check which build you're on | `:about`, `:version`, or `gV` |
| See who's editing what, across agents | `:agent list` / `:agent registry` |

## Child input backpressure

A stopped or non-reading child must leave spyc navigation, tab controls and
pagers responsive. Child input is queued in order off the UI thread. The input
queue normally holds at most 8 MiB including the in-flight write, however many
keys that is. If it fills, spyc reports that the new input was not sent. Paste
again after the child resumes reading. Typing stops at the first key that
didn't fit, and `^c` starts it again. A single paste over 8 MiB gets a separate
size-limit error; retrying that paste cannot help.

A tab whose program runs in a jar counts what waits on its way to the jar
toward the same 8 MiB. Its jar holds up to 16 MiB the program hasn't read;
past that, input waits in spyc until the program reads, as it would in a
terminal, and the tab says `input waits:` with the jar's reason and how many
bytes wait. A paste reaches the program whole and in order: no part of it goes ahead of a part
still waiting. If the jar stops taking the tab's input partway, nothing
after that goes, and the tab says how much went (`only N of M bytes of input were sent: …`).

File piping (`^a P`) above 8 MiB shows the size and asks `y/N` before sending.
Only an unmodified `y`/`Y` proceeds; Enter, Esc and other keys cancel without
sending content. Confirmation permits one large payload only when the queue is
empty. It keeps the original bracketed paste together on the worker and accepts
no further input until that batch finishes. It does not wait on the UI thread.
Accepted input can remain queued while the child is stopped. Closing its tab
retains process-group shutdown; an independently grouped background job can keep
a detached writer alive if it retains the slave PTY.


`scripts/pane-input-smoke.py` uses a dedicated `tui-test` session and a disposable
raw-mode child that does not read stdin. A synthetic paste fills the PTY while
spyc's own activity pager must still open. It also checks capture input, a
pane producing continuous output, session restore and cancellation/complete
byte delivery of a confirmed 9 MiB file pipe. A failure can capture a macOS stack sample
before killing the owned test child. It never drives the user's current pane.

### Test interruption, exit and report lifetimes

`scripts/agent-interrupt-smoke.py` uses a raw-mode controlled child with an
agent profile and real pane-bound spyc MCP reports. It verifies ordinary input
preserves working, Escape/`Ctrl-C` returns to idle through silence, and a newer
report restores working. Exit cases use a file trigger without pane input,
then check idle and rejection of a late report. The TTL case requests an
oversized lifetime and checks the capped diagnostic expiry.

```sh
python3 scripts/agent-interrupt-smoke.py --binary /tmp/spyc-build/spyc \
  --agent claude --scenario escape --output /tmp/spyc-interrupt-claude
python3 scripts/agent-interrupt-smoke.py --binary /tmp/spyc-build/spyc \
  --agent codex --scenario exit_blocked --output /tmp/spyc-exit-codex
python3 scripts/agent-interrupt-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario ttl --output /tmp/spyc-report-ttl
```

The driver records captures, activity dumps, manifest, late-report result and
host exit state. It quits the test host through the UI and requires exit code
zero. Controlled child exits use code seven. Native agent/hook execution and
trust are not part of these replay cases.


### Test recorded Codex command scrollback

`scripts/codex-transcript-smoke.py` mounts a sanitized real command-execution
record in a disposable Codex session directory. A controlled alt-screen child
allows the actual `Ctrl-A v` transcript path to open; the recorded command is
never executed. Cases cover a recorded argv command and result, duplicate
identity, and mixed legacy/malformed records. Each case hides and restores tool
lines with `t`, reloads, retains prose and quits the host through the UI.

```sh
python3 scripts/codex-transcript-smoke.py --binary /tmp/spyc-build/spyc \
  --scenario recorded --output /tmp/spyc-transcript-recorded
```

Use `--scenario duplicate` or `--scenario mixed` for the other cases. The driver
preserves recordings, viewport captures, fixture/binary hashes and host exit
state. Native Codex execution and hook trust are not exercised.


`scripts/codex-restore-smoke.py --binary /absolute/path/to/spyc --output /tmp/new-output`
uses a disposable HOME and saved session with controlled Codex-named children.
Its four `--scenario` values are `leading_unknown`, `middle_prompt`,
`trailing_image` and `all_refused`. The first three restore through `spyc -r`,
check the selected tab, activity dump and session-info reasons, then verify the
refused record survives autosave and quit and repeat the restore. The last
checks a wholly refused session executes no child and remains saved unchanged.
Each host must quit with exit code zero and no signal. This covers spyc's restore
behaviour without running native Codex or approving hook trust.
