# What spyc does

spyc is a file manager for the terminal that you drive with vi's keys. Below the file list it
runs coding agents such as Claude Code, and any other program. So you see your files and your
agents together, and the agents can see which files you picked.

Each part below says what you can do and links to the page with the rest. Small things are here
in full. Press `?` in spyc for every key, or see [the keys](docs/KEYBINDINGS.md). The
[glossary](docs/GLOSSARY.md) explains spyc's words, and [the tour](docs/TOUR.md) shows it in use.

`^a` means Ctrl and `a`, and `^Z` means Ctrl and `z`. `^a c` is `^a`, then `c`.

## Move around

- **`h` `j` `k` `l`** move left, down, up and right. The names are in columns: at the end of a row
  or column of names, you go round to its start.
- **`gg`** goes to the top of the column of names the cursor is in and **`G`** to the bottom.
- **`^F`** goes a page down and **`^B`** a page up.
- **A number first** repeats `h`, `j`, `k` or `l`: `5j` goes down five. The number shows as you type it.
- **`/`** searches the names, and **`n`** and **`N`** go to the next match and the previous one.
- **`^a j`** gives the keyboard to the pane below, and **`^a k`** back to the file list.
- **`Q` twice** quits.

### Search patterns

Capitals don't matter. What you type can be anywhere in a name, so `/env` finds `.env`, `.envrc`
and `environment.toml`. To be more exact:

| You type | It finds |
|---|---|
| `/^env` | names that start with `env`: `environment.toml`, not `.envrc` |
| `/env$` | names that end with it: `.env`, not `.envrc` |
| `/^env$` | the name `env` alone |
| `/*.rs` | names that fit the whole pattern, as in a shell. `*`, `?` and `[` do this |
| `/^a?c$` | the whole name again: `abc`, and the directory `abc/` too |

The `*` that spyc shows after a program's name counts as part of it, so use `/*.sh$` to find
scripts you can run too. A `$` that isn't last is plain text, so `/$RECYCLE` finds `$RECYCLE.BIN`.
The filter `=` takes the same patterns, and [a few words](docs/KEYBINDINGS.md#marks--filters) of
its own.

## See what a key can do

You don't have to learn the keys first:

- **Press the first key of several and wait.** Many keys take a second one, such as `g`, `^a`,
  `H`, `W`, `y` and `m`. A popup lists most of what can follow, in groups after `^a` and `Space`,
  without the keys that can do nothing just then. Press the next key or click its row.
  `Esc` or a click outside closes it. After `^a`, `Esc` also goes to the pane's program, and may
  interrupt an agent, so click instead.
- **Press `.`** for what you can do to the entry under the cursor, or **`^a .`** for the active
  tab. The arrows and `Enter` choose a row. Any other key closes the menu and does its own work.
- **Right-click** for the menu of what is under the pointer. In iTerm2, hold Ctrl too.
- **Click the `=` or `#`** left of a file or a directory for the agents that claimed it.
- **Press `?`** or `F1` for every key. You can search it with `/`.
- **Look at the prompt row.** While it is idle, it shows
  [a few keys of the view you are in](docs/KEYBINDINGS.md#keys-of-the-view-you-are-in).

When you choose a menu row, spyc shows the key that does the same. It stops once you have used
that key three times, and `:hints` lists those keys. The popup comes after 300 ms. The settings
[`menu_hints` and `chord_hint_delay_ms`](CONFIGURATION.md#spycrctoml-at-a-glance) change these.

## Browsing files

`Enter` opens a directory, a file or a picture. `=` shows only the names that match. Pick files
with `t`, then copy, move or remove them with `c`, `M` and `R`. A copy or a move asks
once before it replaces files. What you remove goes to the graveyard, and `:graveyard` or `:undo`
brings it back. `yy` copies files into the inventory, which keeps them until you put them down in
another directory with `p`.

- **A second column:** `^s |` shows a file beside the list, and `^s n` opens a second file list
  there. Close that list with `^s x` before you show a file again.
- **Worktrees**, Git's extra checkouts of a repo: `W l` lists them, to take the column to one.
- **Places:** `ma` marks this place as `a`, and `'a` goes back to it. Harpoon (`H`) pins up to nine
  files or directories to jump to.
- **Hidden files:** spyc hides dotfiles and what builds make. `a` shows the first and `o` the
  second, and hides them again.

See [Browsing files](docs/features/browsing.md).

## The agent pane

The pane is a terminal in the lower part of the screen, with a tab for each program. `^a c` opens
a tab and offers to run `claude`. `^a n` goes to the next tab and `^a x` closes one. A dot on each
agent's tab says if it is working, needs you, failed or is done. Any program can set its tab's dot
by printing an escape sequence, [OSC 7501](docs/features/pane.md#activity-dots).

- `^a s` types the paths of the files you picked.
- `^a v` scrolls back through the tab's output, or through an agent's transcript with times.
- `^a u` puts letters on the URLs, paths and SHAs on the screen, to copy, open or
  type them.
- `^a z` gives the pane the whole screen, and `^z` suspends the tab's program.
- `^a F` forks a Claude or Codex conversation into a new tab.
- `:tab @host` runs a program on another machine, over SSH. There, `gf` shows a file of that
  machine in the pager, to read only.
- `:cd host:/dir` shows a folder of that machine in the list, to look only.

Programs run on if spyc crashes or you detach, since each has a small process of its own, called
a jar. `spyc --jars` lists them.

See [The agent pane](docs/features/pane.md).

## Agents and MCP

Claude Code, Codex and Antigravity can ask spyc what you are looking at, move the file list,
search, read git, manage worktrees and report how they are doing. They do so through MCP, the way
agents call tools. The first time you start one, spyc offers to connect it: press `y`.
`spyc --install-skill` gives your agents a guide to these tools.

A strip below an agent shows its model, usage and more (`:agent hud off` hides it). `^a g` shows
the images an agent received, and one you pasted shows small above its prompt till you send it.
In an Antigravity (`agy`) tab, `^a t` shows its thinking. `:copy-answer` copies the agent's last
answer to the clipboard.

See [Agents and MCP](docs/features/agents.md).

## Mouse

The mouse is on. The wheel scrolls what is under the pointer. Click a pane, a tab, a project or a
folder in the status bar's path to go there. When spyc asks a question, you can click its `y` or
`n`. A double-click opens a file, a middle click pastes and a right-click opens a menu. Drag to
select, and let go to copy. `:mouse off` gives your terminal its own selection back.

See [Mouse](docs/features/mouse.md).

## The pager and git views

The pager is spyc's viewer for files and command output. It has search, line numbers, colours for
code, formatted Markdown with its headings listed beside it, CSV files as tables, and a hex view. Changes, commits
and blame open in it too: `gd` shows what changed in a file, and `|` puts old and new side by
side or together. `gp` opens the last view you closed. In the pager, `[b` and `]b` go through the last ten.

See [The pager and git views](docs/features/pager.md).

## Shell and the command line

- `!` runs a command and shows its output as it comes. `^Z` sends it to the background, `:fg`
  brings it back and `:task N` takes a look at it.
- `;` runs a program that needs the screen, above the pane. `$` opens a shell.
- `Space m` lists a Makefile's targets, and letters you type filter them. Choose one to run it,
  as `:make <target>` does. spyc reads the Makefile and runs nothing to list them.
- `:` takes spyc's own commands. Things you seldom need are there and have no key.
- `spyc --cwd-file <path>` writes down where you were when you quit, so your shell can go there.
  `$SPYC_CWD_FILE` does the same.

See [Shell and the command line](docs/features/shell.md).

## Archives

`Enter` opens a zip file or a tarball as if it were a directory, and `u` leaves it. spyc unpacks a
file in it only when you open that file. A compressed tar is different: spyc unpacks it all to a
temporary place when you open it. You can remove, rename, add and edit files, and
`:archive write` writes your changes.

See [Archives](docs/features/archives.md).

## Projects and sessions

You can have several projects open, each with its own columns and tabs. `Space n` opens one,
`Space x` closes it, and `Space j` lists them and those you closed. `Space b` lists every
project's agents, with why each needs you and what it last posted, and `Space h` its remote
hosts. From the pane, press `^a` before `Space`.

spyc saves your session as you go. Quit with `Q` twice, and `spyc -r` later brings back the
projects, tabs and conversations. `^d` twice detaches: spyc runs on without your terminal, and
`spyc attach` comes back. `spyc attach -d` takes a session that is open in another terminal.

See [Projects and sessions](docs/features/projects.md).

## Status bar

From left to right, it shows:

1. The spyc pepper. It glows while spyc works on something you may be waiting for.
2. `⚠N` if spyc's own error log has lines you haven't seen. `:stderr` shows them.
3. The session's name, then the project's. With several projects open, each has its name and
   the dot of its most urgent agent.
4. The directory you are in. If there is no room, its middle is left out.
5. The git branch, with a `*` if there are changes, such as `main*`.
6. The active tab's agent.
7. What is out of the ordinary in this file list, such as `[picks:3 hidden:14]`. If there is no
   room, that is `[p:3 h:14]`, or nothing. See
   [the fields and `status_flags`](CONFIGURATION.md#status-bar-state--layout-status_flags).

`:whoami` shows `user@host`, and `I` shows it with the session's details. With colours off (`C`),
the bar is plain text, with no pepper, branch or agent.

## See which part has the keyboard

- The part without the keyboard is dimmed, and the pane's divider is brighter when the pane has
  it. A program can dim some of its text too, and that text gets no dimmer. `^a d` turns the
  dimming off and on.
- The file list's cursor is duller while the pane has the keyboard.
- The pane's cursor is a block. A full-screen program, such as vim, draws its own.

If there is room, the divider also shows the active tab's directory. A `↪` before it says that
the program has moved from where it started. A directory you opened through a link keeps the link's
name there.

## Configuration

Your settings are in `~/.spycrc.toml`: keys, such as `map <F7> git_blame`, colours, layout,
startup tabs, prompts for your agents and more. A project can have its own. spyc reads them again
when you save, and `^R` does it by hand. `spyc --print-config` prints nearly all of them.

See [Configuring spyc](CONFIGURATION.md).

## About spyc and its state

- **`Space a`** or `:about`: where spyc and its name come from.
- **`gV`** or `:version`: the version. **`:date`**: the date and time, in UTC.
- **`spyc --licenses`**, from a shell: the licences of everything built into spyc.
- **`I`**: this session, with its process, memory and number of files.
- **`C`**: colours on or off.
- **`:setenv NAME=VALUE`**: a variable for this project's programs, and `-p` keeps it
  ([environment variables](docs/features/shell.md#environment-variables)).
- **`:activity`**: a small see-through window over your files. It shows how often spyc draws the
  screen and how long that takes, its memory, its work on git and files, and which of its tools the
  agents call. `conn:2 bound:1` means that two agents are connected and one of them has a tab. The
  screen has to be about 82 columns wide: on a narrower one spyc says how wide. `:activity solid` shows it with a background, and
  `:activity transparent` without one. `:activity dump` lists each agent's connection, its tab and
  its calls.
- **`:dump-scrollback`**: writes the active tab's scrollback to `spyc-scrollback.txt` in spyc's
  state directory, for when text seems to be missing from `^a v`.

To build spyc yourself, see [BUILD.md](BUILD.md).
