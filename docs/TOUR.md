# A tour of spyc

What spyc looks like in use, a feature at a time. The [README](../README.md) has the short version and how to start; [FEATURES.md](../FEATURES.md) has everything.

## The two panes

A two-pane terminal program. The **top pane** is a vim-flavoured file commander
with git-aware listings; the **bottom pane** is a child process — Claude Code by
default (Codex, Antigravity and zot are first-class too), in practice anything.
They share focus through a screen-style `^a` chord prefix. The pane is a real
terminal emulator, [libghostty-vt](https://github.com/ghostty-org/ghostty) (the
core of Ghostty), so an agent draws just as it would in your own terminal.
spyc runs each agent's own program, signed in however you signed it in, and
never uses or passes on your agent login: see
[spyc and your agent subscription](HARNESS.md#spyc-and-your-agent-subscription).

One spyc holds several [projects](features/projects.md#projects), each
with its own columns, tabs and agents: `Space n` opens one, `Space j` moves
between them, `Space !` takes you to the agent that needs you, whichever
project it's in, and `Space b` lists every agent and what each needs.

Each tab's program runs in a [jar](features/pane.md#tabs-in-jars) of its
own, a small process that outlives spyc: after a crash, `spyc -r` takes every
tab back still running. `^d` [detaches](features/projects.md#detaching-and-attaching)
the way `tmux` does: spyc and its agents keep working with no terminal, and
`spyc attach` brings them back, in this terminal or another, over SSH too.

Codex, Claude Code and Antigravity tabs also have a [native session strip](config/agent-hud.md#agent-hud--pane-agent_hud)
below the child, on by default: attention, identity, context and usage, then
operating mode and recent tools. `:agent hud compact` keeps the first two rows
and `:agent hud off` hides it.

Everything else — vi motions, marks, picks, inventory, pager, shell integration —
is what you'd expect from a keyboard-driven file manager. The MCP bridge is what
sets spyc apart from Yazi, Broot, or Ranger.

<img src="assets/screenshot.png" alt="spyc mid-task: two file columns browsing a worktree's src/ and its repo root, the activity HUD in the top right, three agent tabs on the divider with per-tab activity dots, and the active agent's output filling the lower pane" width="820">

A real session, mid-task: two columns on one worktree (`^s n`), three agent tabs
on the divider each carrying its own activity dot, and the `A` monitor top-right
reporting draws per second, throughput, and every MCP tool the agents have
called. Two bands are blurred — the agent's own status line, and one command
echo carrying an absolute home path.

**The name.** Say it *"spy-see"* — near enough to *spicy*, which is where the
chili comes from. It carries a lineage too: `spy` and the keyboard-driven file
commanders before it, rebuilt from scratch in Rust for the age of coding agents.

<sub>spyc is an independent project, not affiliated with or endorsed by Side Effects Software Inc. or Anthropic.</sub>

## Around the file list

### Read anything, one key

<img src="assets/demo-pager.gif" alt="Opening README.md as rendered markdown, then a Rust file with syntax highlighting, then a binary as a hex dump — all in the same pager" width="820">

Markdown renders, source arrives syntax-highlighted, a binary falls back to a
hex dump — same key every time, no editor, file list still there. Images open as
actual pictures on a terminal with a graphics protocol.

### Keep a file open beside the list

<img src="assets/demo-vsplit.gif" alt="A preview column opening full-height beside the file list with an agent pane below, flipping to top-only and back, swapping to a Rust file, scrolling and widening it, then a second full file-commander in the same column" width="820">

`^s |` opens a live preview column on the cursor file; press it on another file
to swap, again to close. It re-renders when the file changes on disk, so it
doubles as a watch window while something else writes.

### Review it where you are

<img src="assets/demo-review.gif" alt="The git gutter marking modified files, gd opening a syntax-highlighted side-by-side diff, | toggling unified, gb blaming the file" width="820">

The gutter marks what changed; `gd` diffs against HEAD, `|` toggles
side-by-side/unified, `gb` blames. All in-process through gix — spyc never
shells out to `git`.

### Script it in Lua

<img src="assets/demo-lua.gif" alt="Reading a Lua script in the pager, then pressing the key it is bound to and watching every file with a TODO get picked" width="820">

`map T lua todos` binds a key to a script. This one runs spyc's own
gitignore-aware search and picks every file with a TODO left in it. Scripts run
off the main thread behind a kill switch; `init.lua` can register `:` commands
and event hooks too.

### See which agent needs you

<img src="assets/demo-agents.gif" alt="Four tabs at a glance: one agent working, one finished, and a suspended rmatrix. A second agent blocks on a question, turning its tab dot red and pulsing the window border; answering it lets the agent finish and move the file list" width="820">

Each tab carries a live dot — pulsing while the agent works, settling to a
hot-red square the moment it blocks — and that transition fires a border pulse
and a desktop notification, so you get pulled back from another window. Driven
by the agent reporting its own status over MCP, not by scraping the screen.

## The MCP bridge

On startup spyc runs a local MCP server, and the agents it launches find it with
no flags and no per-project setup. The agent can then ask spyc:

- **What you're looking at** — `get_spyc_context`: cwd, cursor file, picks,
  inventory, active filter, git branch.
- **Where things are** — `search_paths` / `search_content` (gitignore-aware),
  plus `search_picks` and `search_inventory` for state generic filesystem tools
  can't see.
- **Git and worktrees** — status, log and diff in-process, plus worktree
  create/open/remove without ever shelling out to `git worktree`.
- **What a tab runs** — `get_pane_info`: its command, its jar and the process
  in front of its terminal, as `:pane-info` shows it.

The handshake has to stay short, so the depth ships as an installable skill:

```sh
spyc --install-skill      # → Claude Code, codex, and agy skill dirs
```

spyc offers a `[Y/n]` update when its copy moves ahead of yours, never
overwrites edits you've made, and is managed in-app with `:skill`. spyc's MCP
entry and status hooks go into each agent's own configuration, once, when you
say yes at its first launch; multiple spyc instances share them, and
enterprise `managed-mcp.json` policies are respected — see
[INSTALL.md](../INSTALL.md#mcp-configuration).

## Running multiple agents

Each tab's **activity dot** answers *which one needs me* — a warm breathing dot
while working, a settled square when blocked or done, a red cross when a program
reports it failed, a hollow circle while it waits on background work that will
wake it — with a desktop notification when an agent blocks, fails or finishes.
Any program can set its tab's dot with OSC 7501, a shell script included. `^a F` forks a Claude Code or Codex conversation
into a new tab, so you can try another approach without losing the first. An
advisory **scope registry** (`register_scope` / `list_scopes` /
`wait_for_scope_clear`) keeps parallel agents off each other's files. Sessions
auto-save within seconds of any change, so a crash loses almost nothing and
`spyc -r` resumes every tab and conversation. A crash also leaves a report in
spyc's state directory and prints a link that fills in a GitHub issue; spyc
sends nothing itself. Design:
[docs/AGENT_ORCHESTRATION.md](AGENT_ORCHESTRATION.md).

## Keybindings

The essentials. Press `?` in spyc for the full overlay, or see
[docs/KEYBINDINGS.md](KEYBINDINGS.md) for the complete map.

| Key | Action |
|-----|--------|
| `h` `j` `k` `l` | Move (counts work: `5j`) |
| `Enter` / `e` | Open in pager / open in `$EDITOR` |
| `t` | Pick / unpick a file (multi-select) |
| `^\` or `F10` | Toggle the agent pane |
| `^a j` / `^a k` | Switch focus between list and pane |
| `^a s` | Send picked paths to the pane |
| `gf` / `gF` | Jump from pane output to a file (+ line) |
| `F` / `:grep` | Fuzzy filename finder / project content search |
| `?` / `Q` | Full help overlay / quit (`q` is reserved for macro recording) |

## Configuration

spyc reads `.spycrc.toml` from `~/.spycrc.toml` (user) and `./.spycrc.toml`
(project), applying changes live. With no `~/.spycrc.toml` yet, start from the
commented template of every default (this replaces a file already there):

```sh
spyc --print-config > ~/.spycrc.toml
```

Rebind keys, set colours and layout, open your usual tabs at launch, save prompt
templates, tune agent notifications, script in Lua. Note that `^a` and `^w` are
reserved as chord prefixes, a project-local config can't bind executing verbs,
and a project's startup tabs open only after you approve that exact list — full
reference, including all three rules, in [CONFIGURATION.md](../CONFIGURATION.md).
