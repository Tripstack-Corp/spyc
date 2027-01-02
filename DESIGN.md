# spyc Design

This document defines the **UI design language**: component names,
visual conventions, interaction patterns, and the philosophy that
new features should fit. The goal is that extensions land in a
recognizable, consistent shape rather than as one-off widgets.

For *engine* decisions (concurrency, persistence, MCP), see
[`ARCHITECTURE.md`](ARCHITECTURE.md). For per-module navigation,
see [`AGENTS.md`](AGENTS.md).

## Theme: tokyo-night with a pepper

The palette descends from tokyo-night, recolored slightly to suit a
file-commander mood. Defined in `src/ui/theme.rs`. Every named role
ships a default; `.spycrc.toml`'s `[colors]` table overrides them.

| Role | Default | Used for |
|---|---|---|
| `dir` | tokyo blue | directory rows |
| `exec` | soft green | executable / git-added marker |
| `symlink` | cyan | symlinks / git-renamed marker |
| `file` | off-white | regular files |
| `cursor_bg` | warm terracotta | cursor row when list focused |
| `cursor_bg_dim` | muted indigo | cursor row when pane focused |
| `pick` | amber | picked rows / `~` modified marker / pepper accents |
| `take` | lavender (alt) | inventory rows (taken into the cache) |
| `status_user` | lavender | session-name segment background |
| `status_path` | pale lavender | path segment foreground |
| `status_suffix` | indigo grey | suffix segment (`[picks:3 …]`) |
| `prompt_prefix` | amber | the leading `:`, `!`, `;`, `/`, etc. |

**Mono mode** (`C` toggle) drops to default terminal colours with
modifiers (BOLD, DIM, REVERSED) carrying the structural information.
Anything new must read in mono — no role-only-by-colour. So an agent's
state has a shape of its own there: `●` working, `○` waiting, `■` needs
you, `✕` failed (or a tab whose program ended, which its words tell apart), `·` idle, and `◊` finished, which in colour is a teal
`■`. The marks of the states a project's chip shows and their words
(`needs you`, `finished`) have one source, `ui/project_chips.rs`, for the
tab bar, the chips, the agent board and the notifications. A new mark is one
column wide wherever it is drawn: `◊` is, while `□` or `◇` takes two in a
terminal set to draw East Asian ambiguous characters wide.

## Component vocabulary

These are the names. Use them in code and when writing.

### Layout components

- **Status bar** — single row, powerline segments. Top by default,
  bottom via `[layout] status_position = "bottom"`. Segments, in
  order: pepper logo `🌶️` · session name (`SAFFRON_CUMIN` style) ·
  `PROJECT_HOME` (basename) · path · git branch + dirty flag · agent ·
  suffix (`[picks:3 hidden:14]`), widest scope first: the session holds
  the projects. When the terminal is narrow, the suffix switches to its
  short forms (`[p:3 h:14]`) before the path is cut, the session name
  gives way before the path drops under 16 columns, and then the path is
  shortened in the middle. While several projects are open, the
  **projects** segment takes the place of `PROJECT_HOME`, after the
  session name: a chip per project, its label
  (the one in view a tab in the list cursor's colours, bold, entered and
  left by powerline's solid arrow, reversed in mono; the others dim, on a
  deeper brown than one project's segment) and the tab dots' glyph for
  its most urgent agent, parted by powerline's thin chevron
  (`U+E0B1`; `|` in mono: `spyc ■ | web ● | api`). It uses all
  the room the bar has, and gives way last, after the suffix's long form, the
  path's middle and the session name (mono keeps the name), never to under a
  third of the bar. It narrows in steps (the other projects' longer labels cut to one
  length in the middle, then the label in view's,
  `w…ud ■ | inventory_platform | docs ●`; then `spyc 2/4 ■`; then
  `spyc ■`), none of which drops a block in another project: the last
  cuts the label before it loses that `■`. Each step holds its width as
  the agents change: a glyph's place stays, blank, while there is nothing
  to show, so the segments after it never shift.
- **The other column's host** — with two columns the bar describes the one
  with the keys. When the other one is on another host, `buildbox:/srv` is
  drawn over that column's own part of the bar, in `status_suffix` (DIM in
  mono), on no segment. It takes only what the segments leave blank, so none
  is cut for it. The host is whole or absent; the path gives way first, from
  its start: `buildbox:/srv/app`, `buildbox:…/app`, `buildbox:…`, nothing.
  Where the left column's half has no room for any of these, its host is at
  the bar's right end instead, never in both places. It has a mark there that
  points left, `< buildbox:/srv/app`, as it is over the other column, and the
  mark stays while anything of the name does.
- **List** — the file area. Vi-navigated. Each row is a gutter of two
  cells, then the name with its kind's suffix (`/`, `*`). The gutter holds
  Git's pair, staged then unstaged, or `*` for a picked row or `+` for one
  taken, which hide the pair. Harpoon has no mark here, and a symlink only
  its colour. The "central widget" — most operations resolve against the
  cursor row or the picked set.
  - **The claim mark** (#2443) is a third cell, left of the gutter: `=` for
    a file an agent claimed, `#` when several did. On the left it never
    touches a name, which may start with either character, and Git's pair, a
    pick and a take all show beside it. A folder that holds a claimed file
    has the mark too, `#` if several agents claimed files in it, so a claim
    can be followed down. The mark is a target of its own: a click on it opens
    who claimed the row, and the name beside it does what it does.
  - A claim never moves the list. Whether it has the cell is settled only as
    the user changes what is shown: another folder, project, filter, sort or
    size, or a page turned. It has it then if a row is marked, or if the
    project has an agent's tab, as agents are who claims. A claim that lands
    in between is marked at once where the cell is there, and at the next such
    change where it isn't; the status bar names it meanwhile. With a claim
    gone the cell stays, blank, until such a change too. The cell changes how
    many names a page holds, so a page turned leaves it to a later change where
    the new page wouldn't meet the last one: paging passes no name by.
  - The cell is on every row and page of the list, so the names line up. The
    other column doesn't widen with it. A list under 11 columns never has it:
    eight columns of the name come first.
  - The two are different characters, so they read with no colour. In colour
    `=` is lavender and `#` the bold red of a conflict; on the cursor's row
    both take its text colour, as Git's red marks do on its red bar.

  - **The mark of what isn't on this Mac yet** (#2837) is not in the gutter: `⇣`
    comes right after the name, dim, after its `/` or `*`. It takes no width: where
    its name is the longest of a column it is in the gap after that column, and only
    a name that goes to the list's edge gives it its last cell. So no name moves as
    a file comes or is taken away again, and a list with none looks as it always
    has. On a row with a bar it has the name's colour. It is not part of the name:
    a copy of the row leaves it out.

  A list without the cell, then with it and claims:

  ```
    docs/                 docs/
   ~src/               = ~src/
  * a.rs               #* a.rs
  ~~b.rs               =~~b.rs
   ?new.rs               ?new.rs
  ```
  - **A list with no rows** says why in its middle, dim (#2900): the inventory, the
    graveyard or the folder is empty, the masks hide all there is, or nothing
    matches the filter. A second line names the keys that change that, as they are
    bound. It goes first where there is no room, then the first is cut. Where spyc
    doesn't know why, as of a folder still to be read, the list stays blank.
- **Prompt** — one row, anchored opposite the status bar. A
  prefix character indicates mode: `:` command line, `!` captured
  shell, `;` interactive shell, `$` interactive shell handoff, `/`
  search, `=` limit filter, `J` jump, `T` glob pick, `c`/`M` copy/
  move target, `+` mkdir, `O` new file, etc. A prompt can carry a
  *suggestion*, drawn dimmed where the typing goes: it's what `Enter`
  submits while nothing is typed (`J` offers the last path the pane
  printed). Typing replaces it; `→`/`End` loads it for editing.
- **Divider** — pane separator. Rule with tab indicators (`─[1*] claude
  ─[2+] bash`) and the active tab's *live* cwd (`── ↪ /tmp` if
  drifted from spawn). `[SCROLL]` tag right-aligned when in pane
  scrollback mode. A tab whose program ended keeps its name and has a mark in
  its dot's place, and the active one says how it ended where the cwd was
  (`─[5]✕ bash ── exited 1 · ^a R starts it again`). As room runs out the hint
  goes first, then the background tasks' tags, then those words, whole or not
  at all, then the names' letters; a mark never goes. The marks are
  `app/render/ended.rs`'s, the words `pane::tabs::TabEnd`'s.
- **Held label** — a project's chip or a tab's label held down to be dragged
  (#2871): dark text (`cursor_bg_dim`), bold and underlined, on amber (`pick`)
  for a chip and on teal (`take`) for a tab, since the tab in view is amber
  already, from 0.2 seconds after the press or the moment the drag starts
  until it is let go. Without colour a held chip is told from the one in view
  by its underline, in reverse video as that is, and a held tab also by having
  no reverse video. It is as wide as the label it replaces. No agent's
  glyph reads on the amber, so a held chip's glyph sits on a cell of
  `cursor_bg_dim`; a tab's dot stays beside the label, as it always is.
- **Pane** — bottom split. PTY-hosted subprocess (default `claude`).
  Tabs within. `^a` is the prefix (`screen`-style); `^w` is an alias.

### Overlays (mutually exclusive)

- **Pager** — full-screen content viewer. Used for: file content,
  `!` captured output, `gd`/`gD`/`gb` git output, `I` info, help
  (`?`), pane-output dump. Shares a search bar (`/`), `:N` jump,
  hex toggle, line-number toggle, save (`s`), `q` to dismiss.
  Beside a text with parts to go to it lists them in a panel at the
  right, inside its borders: 30% of the pager, 24 columns at least,
  none where the text would keep under 74. `O` shows and hides it,
  `Tab` moves the keys there and back, `<` and `>` or its edge set
  the width. It marks the part being read, and moving in it shows
  that part at once.
- **Top overlay** — interactive `;` command. Embedded `Pane` over
  the top portion of the screen. Owns all keys until the
  subprocess exits, then a single key dismisses.
- **Inventory view** — alternate listing of the per-user file
  cache + graveyard. Toggled with `i`.
- **Session picker** — startup `-r` view, j/k navigation, Enter to
  restore, `n` for fresh.

A **list** in the pager (hosts, projects, agents, worktrees, sessions,
histories) has its name in its title and nothing else there but what the
name is of ("programs on studio"). Its keys are in a section of their own
at the top, over a rule that meets the borders:

```text
┌  remote hosts  ──────────────────────────────────────────────┐
│ Enter programs   t shell tab   c connect   D disconnect      │
│ a add   P production   x take off   / search   q close       │
├──────────────────────────────────────────────────────────────┤
│This project's hosts                                          │
```

- The key is bold in the pick colour and its words are dim, so the two
  part without colour as well. A word or two each, the most used first
  and the one that leaves the list last. A key is never parted from its
  words at the end of a row.
- The section doesn't scroll, isn't copied and isn't searched. Where the
  keys go by the row, it is as high as the highest set needs, so the rows
  don't move with the highlight.
- The rows come first in a short window: all the keys where the list
  keeps 8 rows, else one row of them where it keeps 4, else none. The key
  that leaves is the last to go from that row.
- The keys are data in `src/ui/pager/list_keys.rs`, which draws them. No
  list writes keys into its title or draws its own.

Only one overlay is visible at a time. Pager is the primary; new
overlay-shaped features should generally render *into* the pager
rather than create a new modal type.

### Transient surfaces

- **Flash** — single-line message at the prompt row, cleared on the
  next key. Two flavours: `flash_info` (neutral) and `flash_error`
  (red). The default surface for "something happened" feedback.
  **Use this** for non-blocking notifications; reach for an overlay
  only when the user needs to read more than one line or interact.
  A restart spyc suggests unasked, while the user may be typing to the
  agent, is a flash that names the chord (`^a R`), never a question: a
  letter meant for the agent would answer it.
- **Confirm** — typed-letter inline confirmation embedded in the
  prompt (`y`/`n`). Used by destructive operations (`R` remove, a copy
  or a move that would replace files, worktree delete) and
  interrupt-on-quit. One question covers the whole operation, before it
  writes anything: where, then the one file or how many. Do not introduce a
  separate dialog box — extend confirm. A confirm that comes up
  unasked, while the user may be typing, and ends programs (the jars
  no spyc owns) takes `Y`, shift-y, which no word typed by accident
  gives.
- **The prompt row is never hidden.** A full-screen `V` editor or `D`
  pager paints over it, so while it has something to show (a prompt, a
  flash, an armed chord) it borrows the pane's tab bar, spyc's own
  chrome, as the status bar gives way for a zoomed pane; with no pane
  open, the surface's last row. The editor's text is never what gets
  covered. A prompt shown there has the keyboard: its answer reaches the
  prompt, never the editor or the pager under it. The full-frame modal pager
  is the exception: a prompt raised under it waits until it closes, and only
  a consent, drawn as a pop-up over it, takes the keys.
- **The surface drawn on top has the keyboard.** A modal pager (help, a
  picker, session info) opened from inside the editor or the pane takes the
  keys until it closes, and the cursor of what it covers is hidden meanwhile;
  then the editor or pane has them back.
- **Activity HUD** — tiny right-anchored debug overlay (`:activity`
  toggle). Reports dps, bytes/sec, poll period. Transparent by
  default — coloured text only, so what's beneath shows through the
  ragged left edge; `:activity solid` restores the opaque colour
  bands. Engineering tool; features should not depend on it.

### Menus

- **Which-key popup** — what can follow the first key of a chord, after a short
  wait. The long ones, of `^a`, `^w` and `Space`, are in groups under short
  headings, side by side where the window has the room. A heading says what its
  rows have in common, so a label says only the rest: `next` under `Tabs`. Rows
  are in the order of use. A row whose key can do nothing just then is left out
  (`t` but in an agy tab, `>` and `Del` with no lines held), while the key stays
  bound; one of a pair (`j` and `k`) stays with the other, and `!` stays, as
  "nobody needs you" is an answer. A group is never parted between columns, and
  a heading takes no click. In a small window the blank lines go first, then the
  labels wrap, then the headings go, and the bottom border counts the rows that
  still have no room: `12 keys not shown`. A popup of a dozen rows or so has no
  headings.
- **Menu** — an object's actions, each with its key. It is the which-key
  popup with no chord armed: the same box and row format, titled with the
  object (the entry's name, the tab's label, `pane tabs`, `split`, a
  project's label, the pager's title, `make · Makefile`). Its rows come from
  `menu_for`, or `pager_menu` for a pager, or a Makefile's targets for the
  make menu, and a row appears only where spyc would carry out its action.
  A key that works only from the file list says so: `yp (list)`. A row keyed
  by a `:` command runs it as typed (`:diff`, `:fg 2`), or, where the
  command wants an argument, opens the `:` line holding it, the cursor at
  its end, for the user to finish (`:name`). `.` opens
  the cursor entry's menu, `^a .` the active tab's, and a right-click the
  menu of what it lands on, or the leader where nothing there has one.
  `↑`/`↓` highlight a row, `←`/`→` move the highlight to the same line of
  the previous or next column of a menu that flows into several, `Enter` or a
  click fires it, `Esc` closes, and any other key closes the menu and does
  what it always does; the arrows stay with the menu even over a running
  capture. In the make menu alone, a typed character other than `?` filters
  its targets instead, and its title shows the filter. A click outside
  dismisses it and does nothing else; nothing beneath the popup hears a
  click on it.
- **Menu head** — what a menu says of its object above the rows: who claimed
  an entry, under `Claimed by:` or `Claimed inside by:`. A line for each
  agent has the key that goes to its tab, its name and, dim, the rest. A rule
  parts them from the rows. The heading and the rule can't be chosen, and no
  line wraps: a name is cut first, with `…`, then the ages go, then the
  intents. The head never takes a row off a short screen: its lines shrink to
  one, `Claimed by: ^a 1 claude and 2 more`, and where that has no room the
  box's top border has it, `a.rs · claimed: ^a 1 claude +2`: `? all keys` gives
  way to it, then the agent's name, its key and last the file's name, never the
  count.
  The pop-up of a click on a claim mark is a menu of these lines alone, so it
  has `j` and `k` for `↓` and `↑`.
- **Menu hint** — once a row fires by a click or `Enter`, the prompt row
  names its key (`^a n  next pane tab`), in front of the action's own
  message when it has one; a row that opens the `:` line names nothing, as
  the line shows its command. The hint fades for an action once the user has
  fired it by its key three times (`[ui] menu_hints`); a click never counts,
  and the menus themselves never fade. The key that opens a menu is named in
  one place: among the view keys, or, until the first menu opens, by `. menu`
  at the end of the status bar where the prompt row can't show it.
- **View keys** — an idle prompt row names a few keys of the view that has
  the keyboard, `?` always last (`^a Space ?` from the pane, `H` in a
  pager). Anything the row has to say takes their place. `?` opens on the
  same list, and each key is the one the user has bound. A new view adds its
  list to `keymap/view_keys.rs`; the row is for the few keys that get someone
  going, not for every key.

### Native agent strip

The agent HUD occupies rows below an Antigravity, Codex or Claude Code child, under a
dim rule that keeps it from reading as more of the agent's footer. Compact is two rows; full,
the default, adds the tools row and the mode row. Keep six child rows under a mode the user
named and 14 under the default, the tallest question an agent is known to ask at an ordinary
width; collapse full to compact when needed, then hide the strip with its rule. The native
composer stays visible within the child, including in zoom and splits.

A strip nobody asked for explains itself: until its agent has answered, each row says what it
will hold, and its rule ends in the command that hides it until the user names a mode or opens
its menu. One with nothing to read is not drawn. Its rows are decided as the agent starts and
don't change as figures arrive, since each change resizes the agent.

```text
● working     df17b585       opus-5-5 xhigh   spyc ⎇ main    32m
context       336.6k         out 370.2k       hit 98%        compacted 1
tools         271 calls      ✗ 4 failed       ◐ Bash         Bash 182 ✗3 · ✓ Read 41 · Edit 23 ✗1
agents        1              background 5     todo 2/5 (1 active)  hooks ✓   mcp ✓
```

It is one template for every agent with a metrics source: the activity row,
the health cells and the styling are shared, and each agent fills only its
usage, tools and mode cells. The rows form a grid, so a column starts at the
same x on every row. A heading column leads, as wide as the widest state the
activity cell can show, so a change of state never moves a column; value
columns are at least twelve wide, so a count gaining a digit rarely moves its neighbour; a cell with a
column after it is cut past 32, and the repository and branch past 28, so an
unusually long branch name can only push the columns after it so far. As the
frame narrows, whole cells drop from the right, except the activity and the
session, which are cut instead. A waiting agent's note trails the activity row
outside the grid, so it widens no column. While a `working` Antigravity (`agy`)
agent has recorded reasoning in this turn, the fourth row reads `thinking` and
the reasoning's latest line, from the first value column to the right edge,
cut from the left with `…` so the newest words stay in view. The mode row it
stands in for still sizes the columns, so nothing above moves as the agent
starts and settles.

The tools row is collapsed: every call, every failure, what is running (`◌ none`
when nothing is) and the three most called, each marked `✓` when it has no
failures of its own or `✗<n>` when it does. For Claude Code, the mode row adds a
`todo` cell — `TodoWrite`'s list, or `TaskCreate`/`TaskUpdate`'s, as completed
over total, with how many are in progress in brackets — once one of those tools
has reported; named `todo`, not `plan`, since that already names the account's
rate-limit windows on the row above. In Code Mode it adds `scripts`, with `✗`
and `◐` marking those that threw and those running, and `calls/script`, and
the tools row says how many of its calls the scripts made. After the health cells it adds `org`, the
organization its login belongs to, or `auth` and the credential used in the
login's place, omitted rather than `--` without either. For Antigravity (`agy`),
when wired with `spyc --statusline`, the usage row likewise adds its context
share, active-model `5h`/`7d` (and `argon`) quota windows (with pace run-out
estimates in `countdown` mode) and step throughput (`t/s`), and the mode row
adds `background`, `queued`, approval mode, `sandbox`, `plan` tier and a live
running-subagent trailer; under an Orchestrator model, the activity row's model
cell shows the active underlying step model (`Orch → plan <model>`,
`Orch → exec <model>`, or `Orch → <model>`). The full list is the dump's, which
`:agent hud dump` (or `info`) opens, and so does a double-click anywhere on the
strip. The strip is spyc's text, never the child's input: a press there selects,
a drag copies, a right-click opens its menu, and the wheel does nothing.

The activity cell is the tab's own dot in its own colour, with the state in
bold beside it, so the strip and the tab never disagree. The rows below hang
from that dot on a dim `│`, each heading starting under the state's first
letter; a suspended tab, which shows no dot, keeps the same two columns blank.
Row headings are bright and bold; field names are dim and values bright; a key value is bold. Calls are counted in bright text, a running
call is marked `◐` in amber, failures `✗` in red, and a working hook or MCP
connection `✓` in green, with a word only when one isn't working. A stale value
is dimmed rather than labelled. Monochrome keeps the weights and drops every
colour. Unknown values are `--`; zero is measured. A count that may be short
says so with `≥`, or with a `recent` label for a tools row that isn't a full
tally. Totals retain their scopes and never stand in for context occupancy or
account limits. Claude Code's context is a token count; a percentage beside it,
and the plan windows after it, are Claude Code's own figures from its
statusline, coloured green, amber, then red by how close each is to its limit.
Each plan window ends in `↻` and when it resets, as local clock time unless a
countdown is configured.
The engineering Activity HUD remains the separate `:activity` overlay.

## Icons & glyphs

Used sparingly — every glyph below has a specific meaning.

| Glyph | Meaning |
|---|---|
| `🌶️` | spyc logo (status bar, exit summary); glows between two heat-coloured half blocks while spyc is cooking |
| `~` | git-modified file marker; an edited archive member |
| `+` | git-added marker / a member added to an archive / pane-tab activity badge |
| `?` | git-untracked marker |
| `-` | git-deleted marker |
| `>` | git-renamed marker; a renamed archive member |
| `=` | left of Git's marker in the list: an agent claimed the file, or one in the folder |
| `#` | the same, claimed by several agents |
| `⇣` | after a name in the list: on this Mac in name only, opening it downloads it |
| `↪` | live pane cwd has drifted from spawn cwd |
| `↻` | when a plan window resets, on the agent strip |
| `│` | dim, under the agent strip's activity dot: the rows that belong to it |
| `⏳` | `!` captured command running |
| `…` | middle-truncation in a path |
| `*` | active pane tab |
| `[SCROLL]` | pane is in scrollback mode |
| `✕` | in a tab's dot's place: its program ended; grey (`status_suffix`, dim in mono) for code 0, red (bold in mono) for an error or a signal |
| `?` | in a tab's dot's place, amber: how its program ended isn't known, or it may still run |
| `▲` | lavender, reversed in mono: what it stands before (a tab, an agent, a file) is on a production host |
| `[N+]` | bg task #N running with new output (teal, divider) |
| `[N●]` | bg task #N running, quiescent (blue, divider) |
| `[N✓]` | bg task #N exited cleanly (green, divider) |
| `[N✗]` | bg task #N non-zero exit / killed / crashed (red, divider) |

Powerline arrows (``) separate status segments, and its thin
chevron (`U+E0B1`) parts the projects inside the projects segment; both
require a Nerd Font. Mono mode switches to plain spaces, a single rule
and a `|` between projects.

Tilde-collapse (`/Users/x/src/spyc` → `~/src/spyc`) is applied
at every user-facing path display via `paths::display_tilde`. Match
is anchored at directory boundaries. **MCP context output is
exempt** — consumers expect absolute paths.

## Interaction philosophy

### Keys are the API

Every action has a keybinding; every keybinding maps to an `Action`
enum variant. New features add a variant, a default binding in the
resolver, and a help-table row.

The mouse is **fully bound and on by default** (`[mouse] capture`) —
the wheel scrolls whatever is under the *pointer*, buttons focus /
paste / open the menu of what they land on, and drag selects text in the pager, a
non-mouse pane, chrome rows, or the file list. That does not soften
this rule: nothing is reachable by pointer alone, so the keyboard
remains sufficient for everything. One consequence to keep in mind
when documenting: with capture on, the terminal's *own* text
selection needs the Shift bypass (Option/Fn on iTerm2) or
`:mouse off` — it is no longer simply "native selection works."

Every gesture is a shortcut for a key, so the mouse teaches the keyboard. A
click on a tab label or a project's label does what that tab's or project's
key does, and a menu row is a key with its words beside it: the row shows the
key, and once a click fires it the prompt row names the key, until the user
has typed it often enough not to need telling. A pointer route with no key
behind it would be one the keyboard user can't reach and the pointer user
never outgrows, so a new gesture comes with the key it stands for.

### Binding taxonomy — global / frame / pane

Every binding lives in one of three tiers, each with one home. The tier is
tagged on `Action::tier()` and the namespace placement is guarded by
`leader_and_pane_namespaces_respect_tiers` (the leader carries only
`Global`/`Meta`, the `^a` prefix only `Pane`/`Meta`) — so the split is a
build-checked contract, not just a convention.

- **GLOBAL** (`Tier::Global`) — workspace ops that make sense from *any*
  focus: worktree, project (open, close, move between, home), the agent board, session. Home: the **leader** — `Space`
  in the file list. From the agent pane it's **`^a Space`**: a bare `Space`
  is literal text to the child, so it can't be intercepted there; the
  existing `^a` interception (`is_spyc_meta_when_pane_focused`) wakes spyc
  and `Space` enters the menu.
- **FRAME** (`Tier::Frame`) — acts on the file commander: nav, picks,
  filter, sort, marks, harpoon, git, file ops. Home: the letter / `g` /
  `H` / `[`/`]` chords (list focus only).
- **PANE** (`Tier::Pane`) — the pty pane + vertical split: tabs, focus,
  zoom, scroll, send. Home: the `^a` (`^w`) prefix (fires from any focus).
  The vertical split has its own sub-namespace, **`^s`** — `|` open/close,
  `f` flip the height, `n`/`x` the second commander — because the split is
  a family of related shapes rather than one key; `^a |` stays as an alias
  for the open/close, the one member with long-standing muscle memory.
- `Tier::Meta` (help, version, redraw, and `Space !` / `^a !`, the one project
  key reached from inside an agent's pane) is allowed in any namespace.

Vi where it fits, screen/tmux where it doesn't: movement / marks / prompt
editing → vi; pane prefix + tabs → screen (`^a`); worktree (`W` family,
uppercase = "weighty" git-state op) is mirrored under the leader.

When inventing a chord, prefer:
- Single-letter for common file ops (`R`, `c`, `+`).
- `g <x>` for go-to / read-only git (`gd`, `gb`, `gw`, `gf`).
- `^a <x>` for pane scope; `Space <x>` for a global op.
- `:cmd` for a one-shot op that doesn't deserve a default key — and the
  **policy is to keep rarely-used features `:`-only**, re-bindable via
  `map KEY command <name>` (commented examples ship in `--print-config`).
  A dense default keymap is the thing the which-key popup + this tiering
  exist to tame; don't spend a default key on a feature most users won't
  reach for.

Capital is a **stronger** variant of the lowercase where it makes sense
(`y`/`Y`); `c`/`C` is *not* this (`C` predates and is a mono toggle —
document exceptions).

### One shape per job

- Need a long output? **Pager.**
- Need a yes/no? **Confirm in the prompt row.**
- Need short feedback? **Flash.**
- Need to type a value? **Prompt with prefix character.**
- Need to interactively run something? **Top overlay.**

If a feature feels like it needs a *new* surface, the answer is
usually that an existing surface should be extended.

### No spinners on the hot path

Idle dps target is 0. Anything that polls — file watcher, capture
streams, MCP socket — runs in a thread and pushes events; the
loop only redraws when something changed. A folder that takes over 50 ms to
open is named in the prompt row, once and without animation, so the common
case never sees it and a slow one costs a single frame.

## Status segments: grammar

The suffix `[picks:3 hidden:14 sort:mtime]` is a key-value sequence
in fixed order, listing only the column state that differs from rest
(`src/ui/status_flags.rs`). New segments added there must:

- Be one short word, no spaces (`picks`, `inv`, `hidden`), with a
  short form (`p`, `i`, `h`) for when the words would cut the path.
- Show only when they differ from their resting value: no picks, an
  empty inventory, a mask at its configured default and sort by name
  are all silent.
- Stay inside one row even at narrow terminals.

`[layout] status_flags = "full"` restores the every-field bar for
anyone who prefers it.

Don't introduce a third status row. If you need more, the answer is
the `I` info overlay or a flash.

## Naming glossary

| Term | What it is |
|---|---|
| **picks** | per-directory multi-select (lost on chdir) |
| **inventory** | persistent cross-directory file cache (`y` yanks into it) |
| **graveyard** | files removed via `R` or graveyard'd from inventory; recoverable until pruned |
| **marks** | vi-style `m{a-z}` named cursor positions, persistent |
| **session** | workspace snapshot at quit (cwd, tabs, focus, `PROJECT_HOME`, etc.) |
| **session name** | spice-pair display name (`SAFFRON_CUMIN`); editable via `:name` |
| **`PROJECT_HOME`** | sticky per-session project root; `Space p` jumps; new panes open here by default (`[pane] new_tab_cwd`) |
| **`start_dir`** | backtick-jump target; not project-scoped |
| **limit filter** | temporary glob applied to the listing (`=*.rs`); `=` clears |
| **mask** | persistent ignore-glob group (`a` toggles mask 1, `o` mask 2) |
| **pane** | the bottom-split PTY child |
| **tab** | one PTY child within the pane |
| **overlay** | a modal surface drawn over the list/pane area |
| **flash** | one-line transient message at the prompt row |
| **menu** | an object's actions, each row showing its key: the which-key popup opened by `.`, `^a .` or a right-click |
| **prompt** | single-row text input; prefix character indicates mode |
| **resolver** | the FSM that turns keys (with chord state) into `Action`s |

## When extending

A checklist for adding a feature with UI surface:

1. Does it fit an existing surface (flash / confirm / pager /
   prompt / overlay)? If yes, extend that. Reach for a new surface
   only when those genuinely don't fit.
2. Pick a name from the glossary. If the concept is new, name it
   in plain English first; if the name sticks, add it to the
   glossary in the same commit.
3. Pick a key from a chord family that already has a theme. Avoid
   inventing a new prefix.
4. Wire an `Action` enum variant in `keymap/action.rs`, default
   binding in the resolver, handler in the matching `src/app/`
   child module (or `command_table.rs` for a `:`-command), help
   row in `ui/help.rs`.
5. Confirm it reads in mono. If colour carries meaning, also use a
   modifier (BOLD / DIM / REVERSED).
6. Update CHANGELOG, the relevant GitHub Issue (if it closes one), and any user-facing
   doc. ARCHITECTURE only if the *engine* changed; DESIGN only if
   the *language* changed.
