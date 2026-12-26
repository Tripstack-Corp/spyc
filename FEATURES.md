# spyc — features

spyc is a vi-keyboard-driven terminal file manager written in Rust. It's
built for developers who live in the terminal and want a fast, modal
interface for navigating files, running commands, and — critically —
working alongside AI coding assistants like Claude Code.

In the lineage of keyboard-driven terminal file commanders like `spy`, spyc
brings an "always-open workspace" philosophy to modern terminal workflows. The split-pane design lets you browse your
project in the top half while Claude runs in the bottom half, so file
context and AI conversation stay in the same window.

This page is the overview. Each area below says what it covers and links to its full reference; the short ones are here in full. Every key is in [`docs/KEYBINDINGS.md`](docs/KEYBINDINGS.md), and `?` lists them inside spyc.

## Vi-style navigation

Everything is keyboard-driven with vi motions as the foundation.

- **h/j/k/l** movement across a multi-column file listing (`h`/`l` wrap in the row, `j`/`k` in the column)
- **gg / G** to the top or bottom of the cursor's column
- **^B / ^F** page up and down
- **Count prefix** — `5j`, `10k`, etc. with visual display in the prompt area
- **/ search** case-insensitive substring match by default (so `/env`
  finds `.env`, `.envrc`, *and* `environment.toml`); switches to glob
  the moment the query contains `*`, `?`, or `[`. Anchor it with
  `^`/`$` when you want starts-with / ends-with: `/^env` finds
  `environment.toml` but not `.envrc`, `/env$` finds `.env` but not
  `.envrc`, `/^env$` is an exact match. Anchors compose with globs
  (`/^a?c$`). A `$` that doesn't trail the query stays literal, so
  `/$RECYCLE` still finds `$RECYCLE.BIN`. `=` takes the same syntax.
- **n / N** to repeat search forward / backward

## Chord hints (which-key popup)

spyc has a lot of chord prefixes (`g`, `^a`, `H`, `W`, `y`, `m`, `[`/`]`,
…). Rather than memorize them all, **press a prefix and wait** — after a
short pause a popup appears listing every key that completes the chord,
each with a one-line description, flowed into columns. Pressing the next
key (or `Esc`) dismisses it, and so does a click anywhere outside it, which
does nothing else. Clicking a row does what its key does, so the popup is a
menu too, and it still shows the key to learn: once a click fires a row, the
prompt row names its key, until you have typed that key three times
(`[ui] menu_hints`; `:hints` lists what you have learned). It's spyc's
on-demand answer to "what can I do from here?", modelled on Neovim's which-key.

- The delay is `[layout] chord_hint_delay_ms` (default **300** ms). Set
  it to **0** to disable the popup entirely.
- The popup always reflects the *real* bindings — it's generated from the
  resolver, so it can't drift out of date (a test enforces that every
  advertised key resolves to the action it shows).
- **While the prompt row is idle, it shows a few keys of the view you are in**:
  the file list, the inventory, the graveyard, the pane, or a pager beside
  them. A key you have rebound shows as you bound it. `:hints off` clears the
  row for the rest of the run, and `[ui] menu_hints = "off"` for good.
- `?` (or `F1`) still opens the full, scrollable, searchable key reference,
  led by the same keys: those of the view you opened it from.
- **`.` opens the same kind of menu for the entry under the cursor**, and
  **`^a .` for the active pane tab**: what you can do to that one thing, each
  row with its key. The arrows and `Enter` pick a row, `Esc` closes, and any
  other key closes the menu and does what it always does. A right-click opens
  the menu of what it lands on ([Mouse](#mouse) lists them; hold ⌃ on
  iTerm2). Until one first opens, the status bar ends with `. menu`.

## Browsing files

`Enter` descends into a directory, opens a text file in the pager, or shows an image; the `=` limit filter narrows the listing. Picks are a per-directory multi-select, and the inventory a persistent cache of files to put down elsewhere. `c`, `M` and `R` copy, move and remove, and a removed file goes to the graveyard, from which the `:graveyard` viewer restores it. `^s |` previews a file in a second column and `^s n` opens a second file list there, and `W l` moves either column to another worktree. Marks (`m{a-z}`), harpoon's nine pinned slots (`H`) and the ignore masks (`a`, `o`) round it out.

Full reference: [Browsing files](docs/features/browsing.md).

## The agent pane

The bottom of the screen is a full terminal, running `claude` by default, with as many tabs as you open. Each agent tab carries an activity dot saying whether the agent is working, needs you, failed, or is done, and any program can set its tab's dot with OSC 7501. `^a z` zooms, `^a F` forks the conversation into a new tab, `^z` suspends a tab's program, `^a s` sends the selection to it, `^a v` scrolls back through its output or timestamped transcript, and `^a u` labels printed URLs, paths and SHAs to yank or open. Each tab's program runs in a jar outliving spyc (see `spyc --jars`). `:remote connect` readies an ssh host.

Full reference: [The agent pane](docs/features/pane.md).

## Agents and MCP

Every agent spyc launches reaches spyc's MCP server: tools to read the user's view, drive the file list, search, read git in-process, manage worktrees and report the agent's status. `spyc --install-skill` installs a guide that teaches an agent those tools. `:agent hud` shows a strip of the agent's own session facts below its pane, `^a g` lists the images an agent actually received, and `^a t` pages an `agy` tab's thinking history.

Full reference: [Agents and MCP](docs/features/agents.md).

## Mouse

Mouse reporting is on by default: the wheel scrolls whatever is under the pointer, a click focuses it (on a folder in the status bar's path, goes up to it; on a project in the status bar, anywhere between its chevrons, goes to that project; on the background tasks' tags, opens the task viewer; on a prompt's `y` or `n`, answers it), middle-click pastes, and right-click opens the menu of what it lands on (a file row, the pane, a tab label, the pane divider, the background tasks' tags, the split's divider, an open pager, a running `!` capture, or a project, git, agent or session segment of the status bar), or the leader menu anywhere else; on iTerm2, hold ⌃ as you right-click. A drag selects and copies text in a pane, the pager or any chrome row, or file names in the list; a double-click on a file row does what `Enter` does, and on a chrome row takes the whole line; a click beside a centred pager closes it. `:mouse off` gives the terminal its own selection back.

Full reference: [Mouse](docs/features/mouse.md).

## The pager and git views

Files and command output open in a built-in pager with syntax highlighting, ANSI colour, search, line numbers, a hex dump and markdown rendering. Closed views go on a history (`:bprev` / `:bnext`, and `gp` reopens the last). Git diff, show and blame are pager views too, built in-process, with intra-line highlighting and a split or unified layout.

Full reference: [The pager and git views](docs/features/pager.md).

## Shell and the command line

`!` runs a command and streams its output into the pager, `;` runs an interactive one over the file list, the pane still in view, and `$` opens an interactive shell. `Space m` lists a Makefile's targets, read without running it, filters them as you type, and runs the one you pick the same way (`:make <target>` runs one directly). `:` opens a vim-style command line, where the less frequent features live as commands rather than default keys. `^Z` on a running `!` capture sends it to the background, where `:fg` resumes it and `:task N` peeks. `spyc --cwd-file <path>` (or `$SPYC_CWD_FILE`) writes the directory you were browsing when you quit, for a shell function to `cd` into.

Full reference: [Shell and the command line](docs/features/shell.md).

## Archives

`Enter` on a zip or tarball walks into it as if it were a directory, and `u` climbs out. Entering one extracts nothing; a member is read when you open it. Changes to an archive (delete, rename, put, edit) are recorded and written back with `:archive write`.

Full reference: [Archives](docs/features/archives.md).

## Projects and sessions

Workspace commands sit behind the leader: `Space` in the file list, `^a Space` from the pane. One spyc holds several projects (`Space n` opens, `Space x` closes, `Space j` lists and reopens), each with its own columns, tabs and `PROJECT_HOME`; `Space b` lists their agents. A session is saved as you go and on quit, and `spyc -r` restores every project's tabs and agent conversations. `^d` detaches; `spyc attach` returns.

Full reference: [Projects and sessions](docs/features/projects.md).

## Powerline status bar

The status bar uses powerline-style segments in this order:

- Pepper emoji (logo), glowing while spyc is cooking (a copy, a diff, a
  search: work you may be waiting on, once it has run a quarter second),
  then `⚠N` while spyc's own stderr has lines you haven't seen: `:stderr`
  shows them ([Shell and the command line](docs/features/shell.md))
- Session name in all caps (hidden when empty)
- `PROJECT_HOME` basename (hidden when unset)
- While several projects are open, a chip for each in its place,
  with its agents' most urgent glyph ([Projects and sessions](docs/features/projects.md))
- Current path (intelligently truncated)
- Git branch with dirty flag (`main*`)
- The active tab's agent
- Column state, only what differs from rest: picks, inventory items, a
  mask switched from its default, the hidden-entry count, the filter, a
  sort other than by name (`[picks:3 hidden:14]`). A column at rest shows
  none of it.

Under width pressure the suffix switches to short forms (`[p:3 h:14]`)
before the path is cut; past that, the path is shortened in the middle.
`[layout] status_flags` sets how the suffix is written (`auto`, `short`,
or `full` for every field on every frame), and `:set flags=` changes it
for the rest of the run.

`user@host` is no longer in the top bar — run `:whoami` to flash it
in the status line, or open the `I` info
overlay where it appears alongside the session name, project home,
and start directory.

Falls back to a plain text layout in mono mode.

## Focus indicators

When switching between the file list and the pane, focus is
unambiguous:

- **The whole unfocused side dims** — pane content (when the list
  has focus) or non-cursor list rows (when the pane has focus)
  render with SGR 2 / `Modifier::DIM`, so the focus target is
  obvious at a glance. A child's *own* SGR 2 is honoured too, so
  dim text in an agent CLI reads as dim rather than as normal
  weight; because both use the one channel a terminal has for
  "dimmer", the two are indistinguishable on an unfocused pane —
  already-dim text does not get dimmer
- **File list cursor** dims to a muted colour when the pane has focus
- **Pane cursor** shows as a reverse-video block at the pty cursor
  position when the pane is focused AND the child is on the main
  screen (plain shell / REPL). Suppressed when the pane is
  unfocused, when the child has switched to the alternate screen
  (full-screen TUIs render their own cursor — nvim's beam, vim's
  block, etc.), or when the child has explicitly hidden it
  (`\e[?25l`)
- The divider rule brightens when the pane is focused
- The divider also shows the active tab's *live* cwd. If the subprocess
  has `cd`'d away from where spyc launched it, the cwd is prefixed
  with `↪` and rendered in the active-tab colour — useful when a `bash`
  tab has wandered. A folder opened through a link keeps its name.

## Configuration

`~/.spycrc.toml`, with a project's own `.spycrc.toml` layered on top, holds the keymap DSL (`map KEY action`, `unmap KEY`, and `unix`, `command`, `lua` and `prompt` bindings), prompt templates, Lua scripting, colours, ignore masks, layout and colour depth. Edits apply without a restart, and `^R` reloads by hand. `spyc --print-config` prints a commented template with every option at its default.

Full reference: [`CONFIGURATION.md`](CONFIGURATION.md).

## Info and diagnostics

- **Space a** the about page (also `:about`) — spyc's origin story,
  implementation notes, and where the name comes from, rendered in the
  in-app pager's markdown mode (`m` toggles to the source, `/` searches,
  `y` yanks). The copy is bundled into the binary, so it reads the same
  from an installed spyc as from a checkout.
- **:date** show date and time (UTC)
- **gV** show spyc version (also `:version`)
- **I** session info: PID, RSS memory usage, entry counts
- **:activity** activity monitor: live draws/sec, cells/sec, draw reason
  breakdown (pane/event/other), frame/render/echo peak latencies,
  bg-task / git / fs / mcp rates, pid/rss/threads, build identity —
  fixed-width so it doesn't bounce as rates rise and fall — plus an
  extended section tallying cumulative per-tool **MCP call counts**
  (every agent `tools/call`, read tools included), led by the live
  agent connections and how many are bound to a tab (`conn:2 bound:1`).
  `:activity dump` lists each connection with its tab (or
  `unattributed`, an older proxy), when it connected, and its call
  count, which is how to tell which agents are talking to *this*
  spyc. Transparent by
  default: only the text is painted, in each row's colour on the
  terminal background, so the file list or pane shows through the
  padding (and a click there reaches it). `:activity solid` switches
  to opaque colour bands; `:activity transparent` switches back —
  either one also shows the monitor
- **C** toggle between colour and mono themes
- **:setenv [-p] NAME=VALUE** set a variable for this project's programs
  ([environment variables](docs/features/shell.md#environment-variables))
- **:dump-scrollback** write the active pane's scrollback snapshot
  (one line per row) to `spyc-scrollback.txt` in the state directory — diagnostic for
  the `^a v` capture path when visible content seems to go missing

## Building

```sh
cargo build            # dev build
cargo build --release  # release build
make                   # see Makefile for build, release, cross-compile, install, deploy
```

Cross-compilation targets are available via the Makefile for deployment
to remote hosts.
