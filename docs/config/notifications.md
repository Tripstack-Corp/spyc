# Notifications — `[notify]`

Part of [Configuring spyc](../../CONFIGURATION.md).

The "which agent needs me" signal. When an agent pane changes status, spyc fires
on the **transition itself** (0 delay, not a timer). Three channels:

- **Desktop** — an OS notification / OSC-9 escape naming the tab.
- **Bell** — the terminal bell (BEL).
- **Visual** — spyc's spice-heat gradient **border pulse** (the branded flash).

## The model: Blocked vs Done, per channel

- `Blocked` ("needs me") fires **every enabled channel**, and so does an error
  the agent reports.
- The routine `Done` (a finished turn, once per turn) fires a channel **only if
  that channel opts in** via its `*_done` flag.

By default the **intrusive** channels (bell + flash) stay silent on `Done`,
while the **quiet** desktop ping fires on it too. That keeps a per-turn ring/strobe
from being annoying while you still get a "finished" ping.

## What a blocked agent waits on

A `Blocked` ping says what the agent waits on when its status hook names it:

- the tool a permission request is for, as the agent names it:
  `claude needs you: Bash`;
- `question` for a question (Claude's `AskUserQuestion`, Codex's
  `request_user_input`, agy's `ask_question`), and `plan` for Claude's plan
  approval (`ExitPlanMode`);
- `mcp` for another MCP server's tool, since a server's name can be private;
  spyc's own tools keep theirs;
- why a turn that failed stopped: `claude needs you: stopped: rate limit`.

A wait spyc reads off the screen, where the agent asks with no hook of its
own, names the form it shows:

- Codex: `command`, `file edit`, `mcp` and `network` for its approval forms,
  and `question` for its questions view: `codex needs you: command`;
- agy: `command` (a command, a sandbox bypass, an elevation, and the
  permission editor opened over one), `file edit`, `file access`, `URL`,
  `mcp` and `permission`, from the question its dialog asks.

Claude's "needs your permission" notice names no tool, so the wait keeps the
label of the request before it. The same label ends the agent HUD's activity
row, and `Space !` flashes it with its kind where it lands: `tab 2: permission:
Bash`. It goes when you answer.

The label comes from the hook's metadata or the form's kind alone: never what
the tool would act on, and never the agent's own note, since a desktop
notification can leave the machine. A wait the agent reports itself, or a form
whose question names nothing, pings without one: `claude needs you`.

### What the tool acts on (`blocked_detail`)

With `blocked_detail = true`, a Claude permission request also names what the
tool acts on, after its label, wherever the label shows:

- `Bash`: the description Claude gave its command, never the command itself:
  `claude needs you: Bash · Run the test suite`;
- `Edit`, `MultiEdit`, `Write`, `NotebookEdit`: the file's name alone, without
  its directory: `claude needs you: Edit · main.rs`.

It is off by default, since it is tool input and a desktop notification can
leave the machine, and only your own `~/.spycrc.toml` can turn it on; a
project's `.spycrc.toml` can only turn it off. It is one line: the first,
its control and invisible characters shown escaped (`\u{202e}`), cut short at
60 columns with a count of what's hidden. spyc holds it in memory
only while the agent waits, never in `:activity dump`, `:why-status`, a saved
session or the event log (`:events`), which has the tool alone.

```toml
[notify]
desktop = true            # notify on Blocked (and Done, if desktop_done) — on by default
desktop_via = "auto"      # "auto" | "system" | "osc9" | "both"  (see below)
desktop_done = true       # also ping desktop on Done; false = Blocked-only
bell = false              # ring the terminal bell (BEL)
bell_done = false         # ring on Done too (default: Blocked-only)
visual = true             # the spice-heat border-pulse flash — on by default
visual_done = false       # flash on Done too (default: Blocked-only)
suppress_focused_tab = false  # stay quiet about the tab that has the keyboard
blocked_detail = false    # name what a blocked tool acts on (your own config only)
```

**`desktop_via`** — how the desktop ping is delivered:

| value | behavior |
|-------|----------|
| `auto` (default) | **OSC-9 escape over SSH** (pops on your *client* terminal) + the OS notifier locally |
| `system` | OS notifier only (`notify-rust` — the machine spyc *runs* on) |
| `osc9` | terminal escape only (needs iTerm2 / kitty / WezTerm) |
| `both` | fire both |

`auto` is the "just works over SSH" default: over SSH the ping reaches your
laptop terminal, not the remote box.

**`suppress_focused_tab`**, when `true`, silences the one tab that has the keyboard.
A tab that is only on screen, while you are in the file list, still notifies you. It
is **off** by default on purpose: the keyboard being in a tab doesn't mean that you
are looking at it, and you're usually in another app while the agent works.

## Recipes

```toml
# Quietest useful setup: one desktop ping only when an agent is *blocked*.
[notify]
desktop_done = false
visual = false

# Maximal: ring + flash on every transition, both delivery mechanisms.
[notify]
desktop_via = "both"
bell = true
bell_done = true
visual_done = true

# Terminal-only (no OS notifications), flash on Blocked:
[notify]
desktop = false
# visual stays true → Blocked-only flash

# Silence everything:
[notify]
desktop = false
visual = false
```

Run **`:notify test`** to fire every channel on demand — verify your setup
without waiting for a real agent transition.
