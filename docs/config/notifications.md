# Notifications — `[notify]`

Part of [Configuring spyc](../../CONFIGURATION.md).

spyc can tell you when an agent needs you or has finished, so you can work on
something else meanwhile. It does so as soon as an agent's status changes. It
has three ways to tell you, called channels here:

- **Desktop:** a notification from your system, which names the tab.
- **Bell:** your terminal's bell.
- **Visual:** the screen's border pulses in the pepper's colours.

To try them, type `:notify test`. It fires every channel, even the ones you
turned off.

## Choose when spyc tells you

- **An agent needs you, or reports an error:** spyc uses every channel that is
  on.
- **An agent finished its turn:** spyc uses only the channels whose `_done`
  setting is `true`. Out of the box that is just the desktop notification, so
  nothing rings or flashes on every turn.

Here are the settings with their defaults:

```toml
[notify]
desktop = true            # notify on Blocked (and Done, if desktop_done) — on by default
desktop_via = "auto"      # "auto" | "system" | "osc9" | "both"  (see below)
desktop_done = true       # also ping desktop on Done; false = Blocked-only
bell = false              # ring the terminal bell (BEL)
bell_done = false         # ring on Done too (default: Blocked-only)
visual = true             # the spice-heat border-pulse flash — on by default
visual_done = false       # flash on Done too (default: Blocked-only)
suppress_focused_tab = false  # stay quiet about the tab you're already watching
blocked_detail = false    # name what a blocked tool acts on (your own config only)
```

`suppress_focused_tab` is off because you are often in another app while an
agent works, even when its tab is in view in spyc. Set it to `true` to hear
nothing about the tab that has the keyboard. With the keyboard in the file list,
spyc still tells you about every tab.

### How the desktop notification reaches you (`desktop_via`)

| value | what spyc uses |
|-------|----------|
| `auto` (default) | over SSH, `osc9`; otherwise `system` |
| `system` | the notifications of the machine spyc runs on |
| `osc9` | a message to your terminal, which shows the notification. Works in iTerm2, kitty or WezTerm |
| `both` | both |

So with `auto`, a notification reaches the computer you are sitting at, not the
remote machine. After `spyc attach`, that is the computer you attached from.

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

## What the agent waits for

When an agent needs you, the notification ends with a label that says what for,
as in `claude needs you: Bash`. The label can be:

- the tool the agent asks permission to use, such as `Bash`;
- `question`: it asked you a question;
- `plan`: Claude wants its plan approved;
- `mcp`: a tool of another MCP server. spyc doesn't name it, since a server's
  name can be private. spyc's own tools keep their names;
- why a turn failed, as in `claude needs you: stopped: rate limit`.

Sometimes an agent asks on its screen and doesn't report it. spyc then reads the
question off the screen:

- **Codex:** `command`, `file edit`, `mcp`, `network` or `question`, as in
  `codex needs you: command`.
- **agy:** `command`, `file edit`, `file access`, `URL`, `mcp` or `permission`.
  `command` also covers a sandbox bypass, administrator elevation and the
  permission editor.

A program that reports its own status can say `permission`, `a question` or
`sign-in`.

The same label is at the end of the agent strip's activity row. `Space !` shows
it too when it takes you to the tab, as in `tab 2: permission: Bash`. It goes
away when you answer.

The label never says what the tool would act on, and never repeats the agent's
own note, since a desktop notification can leave your machine. When spyc can't
tell what the agent waits for, you get only `claude needs you`. Claude's "needs
your permission" notice names no tool, so it keeps the label of the request
before it.

### What the tool acts on (`blocked_detail`)

Set `blocked_detail = true` to have a Claude permission request also say what
the tool acts on. You then see it wherever the label shows:

- **`Bash`:** the description Claude gave the command, never the command itself:
  `claude needs you: Bash · Run the test suite`.
- **`Edit`, `MultiEdit`, `Write` and `NotebookEdit`:** the file's name without
  its directory: `claude needs you: Edit · main.rs`.

It is off by default, since it sends part of what Claude is doing to your
desktop. You can turn it on in `~/.spycrc.toml` or in [your own per-project
files](projects.md). A repo's `.spycrc.toml` can only turn it off.

spyc shows the first line only, in at most 60 columns. If it cuts the line, it
says how many characters are hidden. It shows control and invisible characters
as codes, such as `\u{202e}`. spyc keeps the text in memory only while the agent
waits, and never puts it in `:activity dump`, `:why-status` or a saved session.
The event log (`:events`) keeps the label alone.
