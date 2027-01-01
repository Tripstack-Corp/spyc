# A tour of spyc

This page takes you through spyc in about ten minutes, a thing at a time. In a shell, go to a git
repository of yours, type `spyc` and try each part as you read. To install it, see the
[README](../README.md#get-started).

`^a` means Ctrl and `a`. `^a c` is `^a`, then `c`. A command that starts with `:`, such as
`:activity`, is typed in the file list, then `Enter`. For the few keys you'll use most, see
[Keybindings](#keybindings) below. The [glossary](GLOSSARY.md) explains spyc's words.

## The two panes

When spyc starts, you see your files. `j` and `k` move, `Enter` opens what is under the cursor
and `u` goes back up. At the top is the status bar, with the directory and the git branch. At the
bottom, the prompt row shows a few keys you can press.

Now open a tab. Press `^a c`. spyc asks what to run, and `claude` is there already. Press `Enter`
to run it. For another command, such as `zsh`, press `^u` to clear the line and type it. If spyc
asks to connect the agent, press `y`: [below](#the-mcp-bridge) is why. The **pane** opens below
your files, and you type to the program in it.

`^a k` takes the keyboard back to your files, and `^a j` to the pane. The part without the
keyboard is dimmed.

<img src="assets/screenshot.png" alt="spyc mid-task: two file columns browsing a worktree's src/ and its repo root, the activity monitor in the top right, three agent tabs on the divider with an activity dot each and the active agent's output filling the lower pane" width="820">

This is spyc at work, in an older version. There are two columns of files and three agents with a
dot each. At the top right is spyc's own activity monitor (`:activity`). Two parts are blurred, as
they were private.

The agents are your own programs, signed in as you signed them in. spyc never uses your login or
passes it on: see
[spyc and your agent subscription](HARNESS.md#spyc-and-your-agent-subscription). The pane is a
full terminal, so an agent looks as it does anywhere else.

## Around the file list

Press `^a k`, so that the keyboard is in the file list.

### Read anything, one key

<img src="assets/demo-pager.gif" alt="Opening README.md as rendered markdown, then a Rust file with syntax highlighting, then a binary as a hex dump — all in the same pager" width="820">

Press `Enter` on a file. Markdown is formatted, code is in colour and a binary file is shown in
hex. An image opens as a picture, if your terminal can show pictures. `q` closes the view, and
you are back where you were.

To find a file in the list, type `/` and a part of its name, then `Enter`.

### Keep a file open beside the list

<img src="assets/demo-vsplit.gif" alt="A preview column opening full-height beside the file list with an agent pane below, flipping to top-only and back, swapping to a Rust file, scrolling and widening it, then a second file list in the same column" width="820">

Press `^s`, then `|`. The file under the cursor opens in a column on the right, as tall as the
screen. When the file changes, so does the view, so you can watch an agent write it. `^s f` makes
the column only as tall as the list, and `^s f` again as tall as before.

The keyboard stays in the list. `^a b` takes it to the right column, to scroll there, and `^a a`
brings it back.

Move to another file and press `^s |` again to see that one. On the same file, `^s |` closes the
column. `^s n` opens a second file list there instead, and `^s x` closes it.

### Review it where you are

<img src="assets/demo-review.gif" alt="The git gutter marking modified files, gd opening a syntax-highlighted side-by-side diff, | toggling unified, gb blaming the file" width="820">

Git's marks are on the left of each name, such as `~` for a changed file. If you have none, change
a file and save it first. Then, with the cursor on it:

1. Press `gd` to see what changed since the last commit. `|` changes between side by side and one
   column.
2. Press `q` to close it.
3. Press `gb` to see who last changed each line, and `q` again.

### Script it in Lua

<img src="assets/demo-lua.gif" alt="Reading a Lua script in the pager, then pressing the key it is bound to and watching the files with a TODO get picked" width="820">

If a key you want doesn't exist, write it. In the picture, `T` runs a small script that picks the
files here that have a TODO in them. It doesn't come with spyc: someone wrote it, as
`~/.config/spyc/lua/todos.lua`. This line gives it the key, in place of what `T` did. It goes
at the top of `~/.spycrc.toml`, above the first `[section]`:

```toml
keymap = ["map T lua todos"]
```

Scripts can also add `:` commands and answer events. [Lua](config/lua.md) shows how to write one.

## The MCP bridge

This is what sets spyc apart: your agent can see what you see. Agents call other programs through
MCP, and spyc answers them there.

The first time you start Claude Code, Codex or Antigravity, spyc asks to connect it. Press `y`.
You do this once for each agent, and never for each project. If you said no, `:hooks on claude`
connects it later, and `:hooks off claude` undoes it. zot, the other agent spyc knows, can't be
connected.

An agent that was running already finds its new tools only when it starts again. Press `^a R`, then
`y`. It goes on with its conversation, if spyc knows which one it was in. In Codex, then type
`/hooks` and approve spyc's.

Try it: press `^a k`, and `t` on two or three files to pick them. Press `^a j` and ask the agent
"How do these files work together?" It can ask spyc:

- **What you are looking at:** the directory, the file under the cursor, your picks, the filter,
  the git branch and your inventory, the files you copied with `yy` (`get_spyc_context`).
- **Where things are:** files by name or by what is in them (`search_paths`, `search_content`),
  also among your picks and inventory (`search_picks`, `search_inventory`).
- **What git says:** status, log and diff. It can also make, open and remove worktrees, which are
  more checkouts of the same repo.
- **What a tab runs:** the command and the process in front (`get_pane_info`). `:pane-info` shows
  you the same.

When it names a file, press `^a k`, then `gf` to go there.

To teach your agents these tools well, install spyc's guide for them. Run this in a shell, such as
a `zsh` tab:

```sh
spyc --install-skill      # for Claude Code, Codex and Antigravity
```

If you changed the guide, running this again leaves yours as it is and says so. When spyc has a
newer guide, it offers it to you, and tells you if you changed yours. `:skill` says whether the
guide is installed and up to date. [INSTALL.md](../INSTALL.md#mcp-configuration) lists the files spyc writes, and what
to do if your company manages Claude's settings.

## Running multiple agents

### See which agent needs you

<img src="assets/demo-agents.gif" alt="Four tabs at a glance: one agent working, one finished and a suspended rmatrix. A second agent blocks on a question, turning its tab dot red and pulsing the window border; answering it lets the agent finish and move the file list" width="820">

Open a second tab with `^a c`. `^a n` goes to the next tab, and `^a x` closes one. Each agent's tab
has a mark that says how it is doing:

| Mark | The agent |
|---|---|
| `●` that pulses | is working |
| `■` red | needs you |
| `■` teal | is done |
| `✕` red | reported that it failed. If Claude's turn ends in an error, you see the red `■` instead |
| `○` | waits for its own background work, then goes on |
| `·` | has nothing to do |
| `💤` | is suspended, with `^z` |

A shell's tab has only a `+`, for output you haven't seen.

When an agent needs you or fails, the screen's border also pulses and you get a desktop
notification. When one finishes, you get only the notification. `^a !` takes you to the agent
that needs you. The agents report this themselves. Where one doesn't, spyc looks at its screen.
Your own scripts can set their tab's mark too, with
[an escape sequence](features/pane.md#activity-dots), OSC 7501.

### Look closer at one

A [strip](config/agent-hud.md) below a Claude Code, Codex or Antigravity tab shows its state, how
full its context is, its usage, tools and mode, if there is room. `:agent hud compact` makes it
smaller and `:agent hud off` hides it.

`^a F` forks a Claude Code or Codex conversation into a new tab. So you can try another way and
keep the first.

Agents that work side by side can tell each other which files they are about to change, and wait
while another merges. That is a notice, not a lock: see
[working with several agents](AGENT_ORCHESTRATION.md).

### Several projects

One spyc can have several [projects](features/projects.md#projects) open, each with its own
files, tabs and agents. In the file list:

- `Space n` opens one.
- `Space j` lists them, to go to one.
- `Space !` goes to the agent that needs you, in any project.
- `Space b` lists every agent and what it needs.

From the pane, press `^a` first, as in `^a Space j`.

## Leave and come back

In the file list, press `^d` twice. You are back in your shell, and spyc and its agents work on without
a terminal. Type `spyc attach` to go on, in this terminal or another, or over SSH. The first time,
spyc may ask you something first, and it refuses while an editor is open. See
[detaching](features/projects.md#detaching-and-attaching).

To quit, press `Q` twice within two seconds. That ends the programs in your tabs. `spyc -r` lists
your sessions, and the one you choose comes back with its projects and tabs. Their programs start
again. Claude, Codex and Antigravity go on with their conversations, if spyc knows which one each
was in.

spyc saves your session within seconds of each change. If spyc crashes, your programs run on,
since each has a small process of its own, called a [jar](features/pane.md#tabs-in-jars).
`spyc -r` then takes you back to them, unless the computer restarted. After most crashes there is
also a report in spyc's state directory, and a link that fills in a GitHub issue for you. spyc
sends nothing itself.

## Keybindings

These are the keys you'll use most. `?` in the file list shows every key, and so does
[KEYBINDINGS.md](KEYBINDINGS.md).

| Key | Action |
|-----|--------|
| `h` `j` `k` `l` | Move. `5j` moves five down |
| `Enter` / `u` | Open / go back up |
| `e` | Open in your editor (`$VISUAL`, then `$EDITOR`) |
| `t` | Pick a file, or unpick it |
| `F` / `:grep` | Find a file by name / search the text of the project's files |
| `gd` | See what changed in a file |
| `^a c` | Open a tab |
| `^a j` / `^a k` | Give the keyboard to the pane / the files |
| `^a s` | Type the picked files' paths into the pane |
| `gf` / `gF` | Go to the file the pane named / open it at the line |
| `^\` or `F10` | Hide the pane, or show it |
| `^d` `^d` | Detach: everything runs on |
| `Q` `Q` | Quit |
| `?` | Every key |

`q` closes a view. In the file list it does nothing: it is kept for macros, which spyc doesn't
have yet.

## Configuration

Your settings go in `~/.spycrc.toml`. If you have none yet, let spyc write one with a note on
nearly every setting. This replaces a file that is already there:

```sh
spyc --print-config > ~/.spycrc.toml
```

You can change the keys and colours, open your usual tabs at launch, give long prompts a key and
choose when spyc notifies you. Most changes count as soon as you save. Don't give `^a` or `^w`
another use: you would lose every key that starts with it.

`:project config` opens your own settings for one project. A repo can have a `.spycrc.toml` too.
For your safety, that file can't make a key run a command or type to your agent, and its tabs open
only once you approve them. See [Configuring spyc](../CONFIGURATION.md).

## The name

Say it "spy-see", which is close to *spicy*. That is where the chili pepper in the status bar comes
from. spyc follows `spy` and other file managers driven from the keyboard, written afresh in Rust
for the age of coding agents.

<sub>spyc is an independent project, not affiliated with or endorsed by Side Effects Software Inc. or Anthropic.</sub>
