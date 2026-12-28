# Configuring spyc

You can change spyc's keys, colours, layout and more. Your settings go in one file,
`~/.spycrc.toml`. Scripts go in `~/.config/spyc/`. The [glossary](docs/GLOSSARY.md) explains
spyc's own words.

## Make your settings file

If you have no `~/.spycrc.toml` yet, let spyc write one:

```sh
spyc --print-config > ~/.spycrc.toml
```

**This replaces a file that is already there.** If you have one, write to another file
(`> ~/spycrc-template.toml`) and copy what you want from it.

The file lists nearly every option with a note, each turned off with a `#`. To change one, take
the `#` away and edit the value. If the `[section]` line above it has a `#` too, such as
`# [prompts]`, take that away as well. Leave `keymap` where it is, above the first `[section]`:
lower down it does nothing.

Two settings have no line there: a startup tab's [`host`](docs/config/remote.md), and the `home` of
a [file for one project](#settings-for-one-project).

You don't have to restart: spyc reads a file again when you save it. `^R` (Ctrl and `r`) reads
them all at once, and `init.lua` too. A few settings wait until they are next needed:

- startup tabs, for the next start or the next project you open;
- `color_depth`, for the next start;
- `jars`, `codex_daemon` and `new_tab_cwd`, for the next tab.

## Where settings live

| File | What it holds |
|------|-------|
| `~/.spycrc.toml` | your settings for every project |
| `.spycrc.toml` in the directory a project was opened in | a repo's own settings |
| `~/.config/spyc/projects/<name>.toml` | your settings for one project |
| `~/.config/spyc/lua/<name>.lua` | a [script](docs/config/lua.md) you run from a key |
| `~/.config/spyc/init.lua` | a script that adds keys, `:` commands and answers to events |

The first three hold the same settings. When two set the same thing, the lower one in the table
wins. It wins one setting at a time: a `[notify]` in a project's file changes only the lines it
has. Three kinds of setting differ:

- Key bindings, ignore masks and scan patterns from all the files add up. If two bind one key, the
  lower file wins.
- A list of startup tabs replaces the one before it, but a repo's list only once you approve it.
- `codex_mcp` counts only in `~/.spycrc.toml`.

If `$XDG_CONFIG_HOME` is set, `~/.config/spyc` is `$XDG_CONFIG_HOME/spyc`.

### Settings for one project

`:project config` opens your own file for the project in view, and makes it first if there is
none. Use it to give a project its own colour, tabs or keys. Its `home` line says which project
it is for, and the file's name is the project's name. spyc never writes your settings into the
project's directory. See [per-project files](docs/config/projects.md).

### What a repo's file may not do

A repo's `.spycrc.toml` is someone else's text. So spyc takes these from **your own files**
alone, which are `~/.spycrc.toml` and those in `~/.config/spyc/projects/`:

- keys bound with `unix`, `command`, `lua`, `jump` or `prompt`, or to one of the seven
  [actions](docs/config/keymap.md#action-names) that type into the pane;
- [`[prompts]`](#prompt-templates--prompts), the text you have typed to your agent;
- [`[clipboard] command`](#clipboard), which runs each time you copy;
- `jars`, `agent_hud`, `[remote.hosts]` and a startup tab's `host`;
- [`blocked_detail = true`](docs/config/notifications.md#what-the-tool-acts-on-blocked_detail)
  under `[notify]`, which puts more of what an agent does in a notification;
- a [scan pattern](#quick-select-patterns--scanpatterns)'s `url`, unless it is a web page.

spyc warns you when it leaves one out, but not for a key, `agent_hud` or `jars`.

A repo's [startup tabs](#startup-tabs--pane-tabs) would run with no key pressed. So they open
only once you approve that list. The rest of a repo's file counts, such as its colours, its
`default_command` and `[delete] confirm`.

### If a file has a mistake

- **A setting spyc doesn't know** is skipped, and the rest applies. A `config:` message names the
  file and the setting, such as `pager.scrollback_lines`.
- **A mistake in one place** costs you only that. It can be a `keymap` line spyc can't read, a
  value of the wrong type, or a `[[scan.patterns]]` with no `regex` or one that doesn't work. The
  rest of the file applies. A `config:` message names the file and mostly the line too, such as
  `~/.spycrc.toml:12: keymap line skipped`. With more than three mistakes, it counts the others.
  Only a colour spyc can't read is skipped without a word.
- **A value of the wrong type in your own file for a project** doesn't put the repo's in force. If
  you write `confirm = "true"` there and the repo says `confirm = false`, neither counts, and spyc
  goes by `~/.spycrc.toml` or else by its default. The repo's does count if you mistype the name of
  a setting, and so do its startup tabs, once you approve them, if yours have a mistake.
- **A section written as a list**, such as `pane = ["claude", "bash"]`, costs you that section, and
  the message names the file and the line.
- **A mistake in your startup tabs** costs you all the tabs in that file, so that `^a 2` never goes
  to another tab than you meant. The file's other settings apply.
- **A file that isn't TOML** is no use to spyc at all: a quote or a `]` is missing, say, or one
  setting is there twice.
  - In a repo's file, you get a `config:` warning, and your own settings apply without it.
  - In your own file, spyc starts with its defaults and says `config error`. If it was already
    running, it keeps the settings it had, but may ask before a delete again. For when it does,
    and when it can't tell which project a file is for, see
    [If your own file is broken](docs/config/projects.md#if-your-own-file-is-broken).
- **An `agent_hud` that is no mode**, in a file of your own, counts as such a file. The strip would
  otherwise show if you mistyped `off`.

If an older spyc also reads the file, it may refuse it because of a setting it doesn't know. Put a
`#` before that setting.

## `.spycrc.toml` at a glance

```toml
[layout]
status_position = "top"        # or "bottom", with the prompt row above it
chord_hint_delay_ms = 300      # how long after g, ^a or H a popup lists the next keys; 0: no popup
color_depth = "auto"           # or "truecolor", "256"
vsplit_mode = "full_height"    # how `^s |` opens a second column; or "top_only"
status_flags = "auto"          # the end of the status bar; or "short", "full"

[pane]
default_command = "claude"     # what `^a c` offers to run in a new tab; $SPYC_PANE_CMD wins over it
tabs = ["claude", "zsh"]       # tabs to open at launch (default: none)
new_tab_cwd = "project_home"   # where a new tab starts: the project's home directory (PROJECT_HOME) or,
                               # if it has none, its start directory;
                               # "worktree_root": the root of the worktree or repo you are in, or the
                               # directory you are in outside one;
                               # "browse_dir": the directory you are in
claude_transcript_scrollback = false # true: `^a v` in a Claude tab opens its transcript, not the terminal's text
agy_transcript_scrollback = true     # the same for Antigravity. In `^a v`, `T` swaps the two
codex_mcp = true               # give codex spyc's MCP tools (~/.spycrc.toml only)
codex_daemon = false           # true: codex tabs share codex's background server, and their dots and
                               # spyc's tools can go wrong; false: they run with `--no-daemon`
preview_pasted_images = true   # keep a copy of an image you paste to an agent, for `^a g`
claude_esc_guard = true        # with Claude's `/vim` on, stop an `Esc` that would interrupt a working
                               # Claude in NORMAL mode (`^a Esc` still sends one)
ctrl_w_prefix = true           # `^w` works as `^a` does, and `^w ^w` sends one to the program;
                               # false: the program gets each `^w` you type in the pane
agent_hud = "full"             # the strip below an agent: "full", "compact" or "off". With no such line,
                               # "full" where there is room
agent_hud_resets = "clock"     # when a plan limit resets: "clock" (3:40pm) or "countdown" (2h05m)
jars = true                    # programs run on if spyc crashes or detaches; false: they end with spyc
                               # (false is deprecated: 3.1 removes it)

[yank]
include_pager_title = true     # what you copy in the pager starts with a line that says where it is from

[pager]
tab_width = 4                  # how wide a tab is in diffs and output (1 or more); in a file it is 8
scrollback_line_numbers = false # `^a v` starts with line numbers (`l` turns them on or off)
outline = true                 # a Markdown file's headings are listed beside it (`O` turns that on or off)
outline_width = 30             # how wide that list is, in percent of the pager (5 to 60)

[markdown]
open_as_rendered = true        # show Markdown formatted (`m` shows the source)

[diff]
intraline = "char"             # what is marked in a changed line: "char" or "word"

[delete]
confirm = true                 # ask before `R` and `dd`; false: don't ask. `:undo` brings files back
                               # either way, but not one you removed from an archive

[remote.hosts]
buildbox = "buildbox"          # a name for `:tab @buildbox`, then its ssh alias

[ui]
menu_hints = "fade"            # a menu row you click names its key; or "always", "off"
menu_hints_fade_after = 3      # until you have used the key this often (1 or more)
```

Below, you find more on some of these, and `[clipboard]`, `[notify]`, `[archive]`, `[mouse]`,
`[colors]`, `[[ignore_masks]]`, `[[scan.patterns]]`, `[prompts]` and `keymap`.

### Agent HUD — `[pane] agent_hud`

The strip below a Codex, Claude Code or Antigravity tab shows its model, usage and more.

- **With no `agent_hud` line,** it has four rows, and fewer or none in a small pane.
- **`"full"`** keeps the four rows in a smaller pane too, and leaves the agent less room.
- **`"compact"`** has two rows.
- **`"off"`** has none.

`:agent hud off|compact|full` changes it for the session. See
[the agent HUD](docs/config/agent-hud.md).

### Claude's vim mode — `[pane] claude_esc_guard`

This is only for you if you use Claude Code's `/vim`. There, `Esc` in NORMAL mode stops what
Claude is doing, so spyc holds back an `Esc` that would. `^a Esc` still sends one. Set
`claude_esc_guard = false` to have every `Esc` go through. With `/vim` off, every `Esc` does
anyway. See [Claude's vim mode and `Esc`](docs/features/agents.md#claudes-vim-mode-and-esc).

### Colour depth — `[layout] color_depth`

spyc draws in 24-bit colour where the terminal can, and otherwise in 256 colours. If it guesses
wrong, set `"truecolor"` or `"256"`, or start one run with `--color truecolor` or `--color 256`.
If `NO_COLOR` is set, there is no colour unless you name a depth. See
[colour depth](docs/config/colour-depth.md), which also covers SSH and GNU screen.

### Vertical-split height — `[layout] vsplit_mode`

`^s |` or `^a |` opens a second column in one of two shapes:

| Value | Shape |
|-------|----------|
| `full_height` (default) | the column is as tall as the screen, and the pane is under the left column |
| `top_only` | the column is beside the file list, and the pane keeps the full width below both |

You can also write `full` for the first, and `half`, `half_height` or `top` for the second.
`^s f` changes an open split from one to the other. A second file list (`^s n`) always opens as
`top_only`.

### Status-bar state — `[layout] status_flags`

The end of the status bar tells you what is out of the ordinary in the column you are in:

| Long | Short | You see it when |
|---|---|---|
| `picks:3` | `p:3` | you picked files |
| `inv:2` | `i:2` | the inventory has files |
| `m1:off` / `m2:on` | the same | you turned [ignore mask](#ignore-masks--ignore_masks) 1 or 2 off or on with `a` or `o` |
| `limit:*.rs` | `l:*.rs` | a filter (`=` or `:limit`) is on; `limit:picks` for `=!` |
| `hidden:14` | `h:14` | masks or the filter hide entries |
| `claimed:claude@2` | `c:claude@2` | an agent, here tab 2's, [claimed](docs/AGENT_ORCHESTRATION.md#inspecting-it) the file under the cursor |
| `sort:mtime↑` | `s:t↑` | the sort isn't by name from A to Z: `n` name, `s` size, `t` time, `e` extension. `↑` means it is reversed |

An open archive, `[ZOOM]` and background tasks with no pane open have marks there too.

- **`auto`** (default) uses the long words, and the short ones when the path would be cut.
- **`short`** always uses the short ones.
- **`full`** shows picks, inventory, masks, hidden files and the sort even when nothing is unusual:
  `[picks:0 inv:0 m1:on m2:on hidden:14 sort:name]`.

`:set flags=auto|short|full` changes it for this run, even if spyc reads your settings again.

### Menu hints — `[ui]`

When you choose a menu row with a click or `Enter`, spyc names the key that does the same.

- **`"fade"`** (default) stops once you have used that key `menu_hints_fade_after` times.
- **`"always"`** never stops.
- **`"off"`** names no key, and hides the keys on the idle prompt row and the status bar's
  `. menu`.

`:hints` lists the hints that have stopped, and `:hints reset` brings them back. `:hints off`
hides them all for this run, until `:hints on`. See [the menus](docs/features/mouse.md).

### Startup tabs — `[pane] tabs`

These tabs open when spyc starts, or when you open the project later. List the commands:

```toml
[pane]
tabs = ["claude", "zsh"]
```

If a tab needs a directory or a name of its own, use a table for each tab instead:

```toml
[[pane.tab]]
command = "claude"
cwd = "~/Work/my-project"   # absolute, from ~ or from where the project was opened
label = "coordinator"       # default: made from the command

[[pane.tab]]
command = "npx @openai/codex --no-daemon"
agent = "codex"             # claude | codex | agy | zot; for a command that starts an agent
```

Use one form in a file, with at most 9 tabs. If a `cwd` doesn't exist, the tab starts where
`new_tab_cwd` says. `host` runs the tab on a [remote host](docs/config/remote.md), and `cwd` is
then a directory there.

The first tab is the active one, and the keyboard stays in the file list. A message sums up what
opened and what didn't. With `spyc -r`, the tabs of the session you choose open instead, and none
if you choose no session. With no list, no tab opens until you open one, with `^a c` for
instance. If the names don't fit the divider, spyc shortens them, so a short `label` for each
helps.

### A repo's tabs ask first

If a repo's file lists tabs, spyc shows you their commands in a pop-up:

- **`y`** opens them, now and at later launches, in place of yours.
- **`n`** opens your own, now and at later launches.
- **`Esc`** opens your own this once, and asks next time.

No other key does anything, so an `Enter` you type by habit approves nothing. The answer is for
that exact list: each command, `cwd` and `agent`, in order. If a `git pull` changes one, spyc
asks again. A changed `label` doesn't count. `:startup-tabs` shows your answer, and
`:startup-tabs forget` drops it. Tabs in your own file for the project open without a question.

Control characters show as codes. If a command is over 120 characters, or the list is too long
for the screen, the pop-up says how much it hides. Then read the file before you press `y`.

If a list has both forms, 10 tabs, or a tab with no `command` or an `agent` spyc doesn't know, you
get a warning, and none of its tabs open.

### An agent started by another command

spyc knows an agent by the program a command starts. With `npx @openai/codex`, `env FOO=1
claude`, `uv run agy` or a script of yours, name the `agent`. The tab then has that agent's
activity dot, hooks, MCP tools and `^a v` transcript. `agy` is Antigravity. For zot, another agent,
spyc has only the dot. If the command names the agent already, `agent` changes nothing.

spyc runs such a command exactly as you wrote it. So a few things differ:

- codex needs `--no-daemon` in the command. Without it, its dot can be wrong, and spyc can't tell
  which tab uses its tools.
- `^a F` can't copy the conversation into a new tab.
- When you bring back a session, Claude goes back to its conversation, since spyc types `/resume`
  for it. The others start afresh.

## `[clipboard]`

```toml
[clipboard]
via = "auto"   # auto | system | osc52 | both
```

`via` says where the text you copy goes:

| Value | What spyc uses |
|---|---|
| `auto` (default) | over SSH `osc52`, otherwise `system` |
| `system` | the clipboard of the machine spyc runs on, by `pbcopy`, `wl-copy`, `xclip` or `xsel` |
| `osc52` | a message (OSC 52) to your terminal, which sets the clipboard of the computer you sit at |
| `both` | both |

A terminal doesn't say whether it took the text, and some have OSC 52 turned off. If you use
tmux, put `set -g set-clipboard on` in its settings. If tmux runs on your side of an SSH
connection, put `set -g allow-passthrough on` there too. OSC 52 takes about 56 KB of text. Over
that, spyc doesn't send the text to your terminal, and says so. With `both`, it goes only to the
clipboard of the machine spyc runs on, and spyc doesn't mention it.

A picture you copy always goes to the clipboard of the machine spyc runs on.

To use a program of your own for text, name it:

```toml
[clipboard]
command = "wl-copy"
```

spyc then ignores `via`, and gives the text to that command's standard input. The command is
split at its spaces and no shell runs it, so put a pipe or a redirection in a script.
`$SPYC_CLIPBOARD` does the same and wins over `command`.

## Notifications — `[notify]`

spyc can tell you when an agent needs you, fails or finishes, by a desktop notification, your
terminal's bell or a pulsing border. See [notifications](docs/config/notifications.md) for the
settings and some recipes.

## The pager — `[pager]`

A Markdown file opens with its headings listed at the right, in a pager at least 100 columns
wide. See [the pager's settings](docs/config/pager.md) to open it without that list or to make the
list wider, and for tabs and line numbers.

## Diff — `[diff]`

In a diff, spyc marks what changed within a line. `intraline` says how much of it:

| Value | From `value` to `values`, it marks |
| --- | --- |
| `"char"` (default) | the `s`: exactly the characters that changed |
| `"word"` | `values`: the whole word, which is calmer in dense code |

Each change on the line has a mark of its own, so what is between two changes stays plain. A line
that changed entirely has no such marks. Nor has a very long one: over about 4,000 characters
with `"char"`, or about 500 words, spaces and signs with `"word"`.

## Archives — `[archive]`

`Enter` opens a zip file or a tarball [as if it were a directory](docs/features/archives.md).

```toml
[archive]
enable = true              # false: Enter shows the archive's bytes
extract_budget_mb = 512    # refuse a .tar.gz or .tar.zst that unpacks to more
warn_over_mb = 128         # ask first when a .tar.gz or .tar.zst file is itself larger
max_entries = 200000       # list at most this many files and directories
max_depth = 2              # how deep archives can be in one another; 0: not at all
write_back = "ask"         # `:archive unmount` offers to write your changes; "never": it drops them
snapshot_max_mb = 64       # keep the old archive in the graveyard, up to this size
```

- **Disk:** most archives take no space to open. But a compressed tar must be unpacked to be
  listed, and an archive inside another must be copied out. `extract_budget_mb`, `warn_over_mb`
  and `max_depth` limit that. The copies go in `~/.local/state/spyc/archives/`, or in
  `$XDG_STATE_HOME/spyc/archives/`. spyc deletes them when you close the archive or quit, or at
  its next start if it was killed. If you have changes you didn't write, spyc keeps them and says
  where, unless you chose to drop them.
- **A suspicious zip or tar:** spyc also asks first if it would unpack to over 200 times its size,
  when that is also over `warn_over_mb`.
- **Long lists:** when `max_entries` cuts a list, spyc says so, and you can't change the archive.
  The limit doesn't save memory on a zip with a huge table of contents.
- **Writing:** spyc writes the new archive beside the old one, checks that it opens and lists the
  right files, and only then replaces the old one. To go back to the old one, if `snapshot_max_mb`
  kept it, rename the new one with `M`, then type `:undo`. If you have removed something since, use
  `P` in `:graveyard` instead.

## Mouse — `[mouse]`

The mouse is on, and the wheel scrolls what is under the pointer. See
[the mouse settings](docs/config/mouse.md) to turn it off (`capture`), or to change how fast the
wheel scrolls and which way.

## Colours — `[colors]`

A colour is a hex value (`"#aabbcc"`) or a name (`"red"`). These are some of the settings, with
their defaults. `spyc --print-config` lists them all:

```toml
[colors]
dir           = "#7aa2f7"
exec          = "#9ece6a"
symlink       = "#bb9af7"
file          = "#c0caf5"
cursor_bg     = "#b85c4a"   # the row the cursor is on
pick          = "#e0af68"   # files you picked
take          = "#73daca"   # files in the inventory
status_user   = "#bb9af7"
status_path   = "#c0caf5"
popup_border  = "#bb9af7"   # the outline of pop-ups
delete_warning = "#801e1e"  # a file while spyc asks whether to remove it
# Diffs, commits and blame:
diff_add_fg   = "#9ece6a"
diff_del_fg   = "#f7768e"
diff_add_bg   = "#122619"   # behind an added line
diff_del_bg   = "#2a161b"   # behind a removed line
```

[BRAND.md](docs/BRAND.md) has the colours of spyc's brand.

## Ignore masks — `[[ignore_masks]]`

A mask hides files you seldom want to see. There are two groups: `a` turns group 1 on and off,
and `o` group 2. Each pattern is a glob for the name of a file or directory. These are spyc's own:

```toml
[[ignore_masks]]
group = 1
enabled = true
patterns = [".*"]                       # dotfiles

[[ignore_masks]]
group = 2
enabled = true
patterns = ["*.o", "*.pyc", "target", "node_modules", ".git", "CVS", "RCS", "Makedepend", "tags"]
```

What you write for a group replaces spyc's patterns for that group, so repeat those you want to
keep. The other group stays as it is. If several entries have the same group, in one file or in
several, their patterns add up.

- Write a directory's name without a `/` at the end: `target`, not `target/`.
- `enabled = true` hides the files from the start. Without that line, the group starts off.

## Quick Select patterns — `[[scan.patterns]]`

`^a u` puts a letter on each URL, path, SHA and IPv4 address in the pane. The small letter copies
it. The capital opens a URL, takes the file list to a path, shows a SHA's commit and only copies an
address. With many matches, a label has two letters. `Esc` leaves. You can add patterns of your own:

```toml
[[scan.patterns]]
name  = "ticket"                # what to call it
regex = "TICKET-[0-9]+"         # what to look for, within one row of the screen
url   = "https://tracker.example.com/browse/{}"   # what the capital opens; {} is the text found
```

`url` is optional. Without it, the capital copies too. If several patterns fit the same text, spyc
tries URLs, SHAs and IP addresses first, then your patterns in order, then paths. It skips a
pattern whose `regex` it can't read, and warns you.

A repo's file can only have a `url` that opens a web page (`http://` or `https://`), since any
other could start a program from the repo. spyc drops another `url` with a warning, and the
pattern still copies.

## Prompt templates — `[prompts]`

Do you send an agent the same message over and over? Give it a name and a key:

```toml
keymap = [
  "map <F6> prompt review",
  "map <F7> prompt explain",
]

[prompts]
review  = "Review % for bugs. Don't change anything yet."
explain = "Explain what %d does, starting from its entry point."
tests   = """
Write tests for %.
Cover the error paths first."""
```

Put `keymap` above `[prompts]`: in TOML, what follows a `[header]` belongs to it. A file can have
only one `keymap`, so add these lines to yours if you have one.

The key types the message into the active tab, and gives the pane the keyboard. **It doesn't
send it.** Read it or finish it, then press `Enter`. Claude and codex take several lines as one
message. Another program may act on each line, though spyc
[holds the lines](docs/features/pane.md#paste-lines-into-a-shell) for some shells.

`:prompt <name>` types one without a key, and `:prompt` lists them.

spyc fills these in:

| In the template | What you get |
|---|---|
| `%` | the files you picked, or the one under the cursor |
| `%i` | the files picked in the inventory, or all of them |
| `%d` | the column's directory |
| `%%` | a plain `%`, so write `50%%` for 50% |

A path inside the tab's directory is relative to it (`./` for the directory itself). Any other path
is absolute. One with a space or another special character is in quotes. A directory ends
in `/`, but a link to one doesn't. `%d/notes.md` has one slash, not two.

If there is nothing to fill in, such as `%i` with an empty inventory, spyc types nothing and says
so. The same goes for a path that isn't valid UTF-8.

## Keymap — the `keymap` DSL

This is where you change what a key does. Each line in `keymap = [ ... ]` binds one key:

```toml
keymap = [
  "map <F5> git_blame",            # does an action, by its name
  "map <F8> harpoon_jump =2",      # does one that needs a value
  "map f unix file %",             # runs a shell command
  "unmap q",                       # does nothing
]
```

`command`, `lua`, `prompt`, `patternpick` and `jump` bind other things. See
[the keymap](docs/config/keymap.md) for each form, every action's name, and why `^a` and `^w`
are special.

## Lua scripting — `~/.config/spyc/`

When a line can't say what you want, write a script. `map KEY lua <name>` runs
`~/.config/spyc/lua/<name>.lua`, and `~/.config/spyc/init.lua` adds keys, `:` commands and
answers to events. Scripts run only from that directory. spyc keeps working while one runs, and
can stop one that runs too long. See [Lua](docs/config/lua.md) for the calls and examples.

## See also

- `spyc --print-config`: nearly every setting, with a note on each.
- [README.md](README.md): how to install spyc and begin.
- [FEATURES.md](FEATURES.md): what spyc does.
- [docs/KEYBINDINGS.md](docs/KEYBINDINGS.md): every key.
