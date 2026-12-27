# Projects and sessions

Part of spyc's [feature reference](../../FEATURES.md). Workspace-level commands, several open projects, and saving and restoring a session.

## Global menu (leader)

Workspace-level commands live behind a **leader** so they're reachable
from anywhere — including while you're typing to the agent in the bottom
pane. The leader is **`Space`** in the file list; from the pane it's
**`^a Space`** (a bare `Space` is literal text to the child, so `^a`
wakes spyc first, then `Space` enters the menu). Hold it and the
which-key popup lists the options:

- **`Space w l` / `w n` / `w d`** — worktree list / new / delete (the same
  submenu as the `W` prefix, which still works in the list).
- **`Space p`** — jump to `PROJECT_HOME`.
- **`Space P`** — set `PROJECT_HOME` to the current directory.
- **`Space n`** — open a directory as a project, and go to it.
- **`Space x`** — close the project in view.
- **`Space j`** — list the open projects, to go to one, and those closed
  lately, to reopen one.
- **`Space Space`** — go to the project you were in last.
- **`Space 1`..`Space 9`** — go to open project N.
- **`Space ]` / `Space [`** — go to the next / previous project, wrapping.
- **`Space !`** — go to the agent that needs you, in any project (`^a !` from
  the pane, two keys).
- **`Space b`** — the agent board: every agent in every project, and why each
  needs you.
- **`Space m`** — the make menu: a Makefile's targets, to run one.
- **`Space s`** — session info.
- **`Space d`** — detach (`^d` in the file list).
- **`Space ?`** — open this help.
- **`Space a`** — open the about page.

The leader holds the workspace commands, the ones that make sense from
anywhere; commands that act on the file view (git, picks, sort) stay on the
`g` and letter keys, and `gw` still jumps to the worktree root.

## Projects

One spyc holds several projects, each with its own columns, pane tabs, config
and `PROJECT_HOME`. **`Space n`** asks for a directory (pre-filled with the
focused column's worktree root, or inside an archive the directory holding it;
`Tab` completes, `~` and `$VAR` expand, and a relative path is read against the
column) and opens it as a project: its `.spycrc.toml` is read as a launch there would read it, and its
`[pane] tabs` start the same way, a repo's own list asking first. Your own
settings for a project go in a file under `~/.config/spyc/projects/` whose
`home` names it: it wins over the repo's file, its tabs open unasked, and its
file name becomes the project's name
([per-project files](../config/projects.md)). A directory
an open project is anchored at is that project's, so `Space n` onto it goes
there instead, and says so when it is the one you're in. **`Space x`** closes
the project in view and takes you to the one you were in last, else a
neighbour. While a tab or an editor in it still runs, or an `[exited ?]` tab's
program may, it asks first, since closing ends them; its agents' scope
claims go, and an agent waiting on one is answered. A copy or a move it
started goes on, and one that fails still says so, naming the project. The project is kept as it was, tabs and all, for `Space j` to
reopen. The only project open isn't closed this way (`:q` quits), and
from inside an editor it says to quit the editor first, since closing would
end it.
**`Space j`** lists the open projects, numbered, each with how many tabs it
has and its home, the one you're in highlighted. Under them, dimmed and
numbered on, come up to five projects closed lately, newest first: those you
closed here, and those a spyc that has since quit had open or had closed,
each with the tabs it saved and how long ago it closed (`closed 5m`, `closed
3h`, `closed 2d`). A project open here or in another running spyc isn't
among them, nor one whose directories have all gone. A session saved by
spyc 2.2 can't say whether that spyc has quit, so its projects come back
through `spyc -r` instead. `j`/`k` and `Enter`, or
`1`-`9`, go to an open project or reopen a closed one, and `K`/`J` move the
highlighted open project up or down one place: it comes back beside
the others with its columns, tabs and split as they were, as `spyc -r` brings
a project back, and you go to it. A tab that would resume a conversation an
agent is in, in another spyc or in one of your tabs here, starts fresh
instead, and the message says how many did. A project you closed while a tab
of it was still starting can be reopened once that tab has been ended: until
then spyc says so, and you try again in a moment. A tab on another host never
holds that up, however long its host takes to answer: opened again, it asks the
host what became of its program. Reopening doesn't start the
project's `[pane] tabs`; `Space n` opens it afresh instead, and it is no
longer listed as closed. `/` searches, and `q` closes the list. Opened from
inside an editor, it has the keyboard until it closes, as help does.
**`Space Space`** goes back to the project you were in last,
**`Space 1`..`Space 9`** to the Nth, and **`Space ]` / `Space [`** step
through them in order, wrapping. With one project open these do nothing at
all. Projects are in the order you opened them until **`:order N`** moves
the one you're in to place N, the others shifting along to make room
(or drag its label along the status bar: [Mouse](mouse.md));
`Space j`, the status bar and a saved session keep the same order. `:order`
alone shows it.

**`Space !`**, or **`^a !`** from inside an agent's pane, goes to the agent
that needs you, in whichever project it is: the one blocked on you longest,
then a tab whose program reported an error, then one that finished while you
weren't looking. A `^z`-suspended one, or one you put off, is passed over. It switches project and tab
and puts the keyboard in that agent's pane, showing the pane if it was hidden
or zoomed away. It flashes the tab and why the agent needs you, in
the words the agent board below uses: "tab 2: permission: Bash", "tab 1:
finished". The tab's menu (`^a .`) has the same after the tab's name, less a
finished turn you have in view. Press it again for the next one;
with nothing waiting, it says "nothing needs you", and how many you have put
off for later on the board. It keeps coming back to a
tab that failed until you press Enter, Esc or `^c` in it, or until the tab's
program ends or reports something else. It works with one project open too,
across its tabs.

**`Space b`**, or **`^a Space b`** from inside an agent's pane, opens the
**agent board**: every agent in every open project, in four groups.

- **Needs you**: the agents `Space !` goes to, in the order it goes to them.
- **Later**: those you put off with `<`.
- **Working**: those at work (`●`), and those waiting on background work of
  their own (`○`).
- **Nothing new**: the rest: idle, finished and seen, suspended or ended.

Each row has the agent's tab dot, its tab's name, where it is (`web:2` is tab 2
of the project `web`; `tab 2` with one project open), how long it has been so,
why, and the git branch it works on. One in a worktree that isn't its project's
own names that too: `feat/login in web-login`. A narrow window cuts them, then
leaves out the worktree, then the branch. They are read when the board opens,
and again once the agent, or another in the same checkout, prints something; one
whose folder is gone shows neither. An agent that finished again before
you looked shows the age of its last finish, and keeps the place its first one
gave it:

| It says | The agent |
|---|---|
| `permission: Bash` | asks to use a tool, with what for when [`[notify] blocked_detail`](../config/notifications.md) is on |
| `question`, `plan` | asks you a question, or has a plan for you to approve |
| `error: rate limit` | stopped on an error |
| `error` | runs a program that [reported one](pane.md) itself; its dot is a red `✕` |
| `finished` | ended its turn; under **Needs you** until you have looked at its tab |
| `needs you` | is blocked, and didn't say on what |
| `waiting: 2 shells, 1 helper` | ended its turn with work running that will wake it |

An agent that says how much work it has in the background shows how many shells
and helpers (subagents) that is, after its own note if it gave one: `waiting:
CI · 1 shell`. Anything else it runs is `1 other task`. These are counts only,
never what any of it is. Claude Code says so as its turn ends, so its count
goes when its next turn begins, and Antigravity says so throughout. Codex
doesn't, and has none.

`j`/`k` step from agent to agent, `Enter` goes to the highlighted one as
`Space !` would, `/` searches, and `q` closes the board. Two keys deal with an
agent without going to it, and move the highlight on to the next that needs
you:

- **`s`** marks a finished turn **seen**. The agent goes to **Nothing new**
  until it finishes another, and going to its tab later shows no recap of the
  turn. An agent that waits for an answer can't be marked seen.
- **`<`** puts an agent off for **later**: a finished one, or one blocked on you
  or failed. `Space !`, the status bar's chips and the terminal title pass it
  by, while its tab keeps its dot. It needs you again as soon as its state
  changes, or it asks something else, even in the same words; no time limit
  brings it back. `<` on it again does. It isn't saved with the session, and a
  project moved to another spyc brings its agents back too.

Both act on what the row shows: if the agent has asked or finished something
newer since the board was drawn, nothing happens and the board says so.

The board follows the agents
while it is open: a row moves when its agent blocks or finishes, and the
highlight moves with it. If the highlighted agent's tab closes, its row stays
and says `tab closed` until you move off it, so `Enter` never goes to another
agent in its place. If only the agent ended, as one started in a shell's tab
can, its row says `ended` and `Enter` goes to the tab. A turn that ends while the board covers its tab counts as
unseen. An agent whose [status hooks](agents.md) aren't set up shows the state
its dot has, read from its screen and output.

**The status bar shows every open project** while there are several: a chip
for each, in the order they were opened, the one you're in drawn as a tab in
the list cursor's colours (reversed in mono) and the others dim, each with the glyph of what its agents most need, as their tab dots show
it: a red `■` when one is blocked on you or failed, a teal `■` for a done you haven't
seen (`◊` in mono), `●` while one works and `○` while one waits on its own background work,
and a blank while they're idle, parted by powerline's thin chevron (`U+E0B1`;
a `|` in mono: `spyc ■ | web ● | api`). The session name comes first,
before the chips, as the session holds them; in a narrow terminal it gives
way to the path, and stays in the terminal title and `Space s`. The chips
use all the room the bar has: no label is cut while the bar fits. As it
narrows the counts take their short form, the path loses its middle, the session
name goes once the path would have under 16 columns beside it, and only then are
the labels cut. The segment keeps its width whatever the agents are doing, so
the rest of the bar never shifts as they work and finish: each glyph has its
place, blank while there's nothing to show. Once the bar is full, the other projects' longer labels are cut to one length, in the middle, so
every project keeps its chip, and the label of the project you're in is cut last
(`w…ud ■ | inventory_platform | docs ●`); narrower, the chips collapse to where you
are among them and the others' most urgent glyph (`spyc 2/4 ■`, project 2 of
4); then the project you're in stands alone, with a red `■` while another is
blocked, which is never dropped: the label is cut first. Each `Space j` row
shows its project's glyph too, as it was when the list was drawn. The terminal
title counts the tabs blocked or failed in the other projects, for when you're in
another window: `🌶️: spyc (■2) · SAFFRON_CUMIN`. A `^z`-suspended agent counts
for nothing in any of these, as its tab shows 💤. With one project open, the
bar and the title read as they always have, and `Space j` lists that project
with any closed lately under it. The coordination dumps
(`:activity dump`, `:agent list`, `:agent registry`) cover every open project
too, each project's agents under its name.

**Click a project on the status bar to go to it**, as `Space N` does,
anywhere between the chevrons either side of its label, and the collapsed count (`2/4`) to list them all, as `Space j` does. A
right-click on a label goes to that project and opens its menu: close it,
jump home, re-home it here, list, open, step between and go to the agent
that needs you; one on the count opens the list, open and step rows alone.
With one project open, a right-click on its segment opens its menu, less
close and stepping ([Mouse](mouse.md)).

## Project home & session name

Each project has a **`PROJECT_HOME`** (a sticky project root), and each
spyc run a **session name** (a spice-themed label like `SAFFRON_CUMIN`).
Both are shown on the top bar, the session name first (while several
projects are open, their chips take the project's place) and persist across
`spyc -r`.

- **At launch** — `PROJECT_HOME` starts as the directory you launched
  spyc in, a repository or not. `:project <path>` changes it, and
  `:project clear` clears it.
- **Keys** — `Space p` jumps to `PROJECT_HOME`; `gP` (or `Space P`) sets it
  to the current directory; `gS` re-points the start directory (target of `` ` ``).
  A directory is one project's home: setting another open project's home (or
  clearing a home onto one, or moving a homeless project's start directory
  onto one) is refused, naming that project. A start directory is one
  project's too, so moving one onto another project's is refused.
- **Commands** — `:project` prints; `:project .`, `:project <path>`,
  `:project clear` manage the value. `:project config` opens the project's
  own config file in the editor, making it first if it has none
  ([per-project files](../config/projects.md)); `./config` reaches a
  directory named `config`. `:project name <NEW>` renames the project in
  view, in the status bar, `Space j`, the terminal title and the `-r`
  picker; `:project name` alone says its name, and `./name` reaches a
  directory named `name`. `:startdir` manages start dir.
  `:name <NEW>` renames the session (normalized to
  `[A-Z0-9_]`), unless another running session, or a saved one no spyc runs, goes by that name, or the name is too long
  for the session's socket, which spyc then says; a click
  on the session's name on the status bar, or its menu's `:name`, opens the
  `:` line holding `name` and the current name, to edit. `:whoami` flashes `user@host`.
- **New pane tabs** open in `PROJECT_HOME`, or the start dir when the
  project has no home (`^a C` asks where instead). Set
  `[pane] new_tab_cwd` in `.spycrc.toml` to `"worktree_root"` (the
  focused column's worktree/repo root, `gw`'s target) or `"browse_dir"`
  (open in the current listing dir, "open here").
- **Session names** are generated at session creation from ~30
  spices, joined pairwise: `CUMIN_SAFFRON`, `HARISSA_SUMAC`, etc.,
  never one a running or saved session already goes by. Shown as the
  primary column in the `-r` session picker so you can pick by memory
  instead of by timestamp. A name belongs to the session whose jar is
  running under it: a `^d` that finds another session's jar under its
  name, or a `-r` restore of a name another running session goes by, takes
  a new name and says so. A `^d` that can't start a jar under eight names
  in turn stays, under the name it had. A `^d` whose jar exits before it
  answers stays and says how the jar exited; one that can't tell whose jar
  holds the name stays and says so, naming the socket it found there,
  under the same name. A socket left at the name by a session whose jar
  died, with its lock file or without, holds nothing back: the new jar
  takes the name's lock, then the socket's place. A `^d` whose jar
  hasn't answered after a few seconds says so on the status line and keeps
  waiting; `^d` again stops waiting, ends that jar, and spyc stays. A
  `:detach project` or `:detach tab` whose session's jar hasn't answered
  says so too, and `^d` then stops waiting and ends that jar; the project
  or tab stays, its tabs with it. Until the status line says that the jar
  hasn't answered, `^d` is dropped with every other key. A `^d` that comes
  just after such a wait has ended, before any other key, click or paste, was
  likely meant for the wait: spyc says so and detaches nothing, and `^d`
  again detaches it.

## Session management

spyc auto-saves your workspace on quit and can restore it on startup.

- **Crash-sufficient autosave** — beyond the quit-time save, spyc
  re-saves the session ~2s after any change (new tab, `cd`, split
  resize, …), so a hard
  kill (`SIGKILL`, crash, power cut, laptop sleep) loses at most that couple of
  seconds rather than everything since launch. A tab that starts or that
  `^a R` restarts is saved as soon as its program runs, and if spyc crashes
  before that, `spyc -r` still brings the restarted program back. A tab whose
  start still waited for a slow `spyc-jar` is started by it. It only
  writes when
  something actually changed, so an idle spyc does no disk work. When a
  save fails (a full disk, say) spyc says so once, with the cause, and
  tries again by itself, at first after 2 s and in the end once a minute,
  until it works; `:events` then says the session is saved again.
- **Auto-save** — on quit, spyc saves column `a`'s directory, all pane
  tabs (command, label, directory: a shell tab's where its shell is, an
  agent tab's where the agent started), active tab, pane height, focus state,
  the spice-themed session name, `PROJECT_HOME`, the start directory, and
  the vertical split (its shape plus the second commander's cwd, or the
  preview file) — restored on `-r`, reopening columns `a` and `b` where you
  left them. Each column also keeps the file under its cursor, its picks and
  its `=` filter, which come back with it when it reopens in the same
  directory: a pick of a file that has gone is dropped, and the cursor lands on
  the first row when its file has gone. A cursor move alone doesn't make the
  autosave write, so after a crash the cursor is where the last save found
  it. A column `a` whose directory has gone opens at `PROJECT_HOME`.
  Sessions saved by an older spyc still restore. A restore that takes on a
  session spyc 2.x saved says so, once: the session is saved as this
  version from then on, and 2.x can no longer restore it. A restore made
  as a copy leaves 2.x's file as it was, and says nothing of it. A quit with
  nothing to restore (no tabs, split or scope claims) saves nothing, so it
  doesn't take a picker slot; a restored session is still updated.
- **Closed projects** — the projects you closed lately are saved with the
  session too, so `Space j` can reopen one after `-r`, and a restore that
  takes the session on keeps them. They don't count as something to
  restore: a quit with only closed projects to save saves nothing new.
- **`spyc --resume`** (or `-r`) — opens a session picker showing
  the session name (primary column), a human-readable timestamp
  ("just now", "2 hours ago", "3 days ago"), and the cwd, or each
  project with its tab count when the session had several open.
- **Every project comes back** — restoring a session opens every project
  it had open, each with its own tabs, columns and split, in the order
  they were opened, and puts you in the one you were in. A project whose
  directory has gone (a worktree removed after its merge, say), or whose
  home another project of the session already has, stays shut: the rest
  open as a copy, with their own file, and the session they came from
  keeps the project that stayed shut. Once the directory is back, `spyc -r`
  opens that project, even while the copy runs; the tabs the copy runs in
  jars are the copy's from then on, saved in its file and no longer in the
  session's, so one you start again there isn't started a second time. If
  that was the project you were in, you land in the first that opened. A
  project out of view that was inside an archive comes back beside it, cursor
  on it, one `Enter` from where it was.
- **Tabs that can't come back** — an unsupported Codex tab is left unopened
  while the other tabs resume, and its command and conversation stay saved
  for next time. Session info (`Space s`, or `^a Space s` from a pane) lists
  the unopened tabs and why. If every saved tab is refused, the current
  session stays as it was. Such a tab whose program still runs in its jar,
  after a crash say, is taken back from it as any other is.
- **Tabs given a prompt** — a claude, agy or zot tab whose command gives it a
  prompt or runs it once, `claude "fix the tests"` or `claude -p` say, isn't
  started again when spyc knows no conversation of it to resume, since that
  would send the prompt a second time. spyc never knows zot's. The tab says
  so, the restore's message counts it, and `^a R` starts it, sending any prompt
  again. A command with options and no prompt, `zot --provider anthropic` or
  `claude mcp serve` say, starts as before: spyc knows the options of each
  agent and what they take. After one it doesn't know, a newer agent's say, it
  can't tell a prompt from the option's value, so `claude --new-option word` is
  held, and the tab says that spyc can't tell. So is a resume flag it can't
  tell from another option's value (`claude --new-option -c "fix it"`), known
  conversation or not. While its
  program still runs in its jar the tab is taken back. A claude or agy tab
  whose conversation spyc knows goes back to it without the prompt, which the
  conversation has, and so does `^a R`; it is saved without it from then on.
  Where spyc can't leave the prompt out (`claude -p`, a prompt read from a
  file, an option spyc doesn't know with a word after it) the tab is held. A
  command of your own that you told spyc is an agent is started again as you
  wrote it. An agent on another host has no conversation spyc knows, so its tab is
  held whenever its command gives it a prompt, codex's too.
- **Running sessions** — a session another spyc is still writing is
  marked `running` in the picker, and so is one `^d` or `:upgrade` is
  handing to the spyc in its own jar, from the moment it is saved for that
  spyc, as is one `:detach project` or `:detach tab` moves out. Restoring it makes a copy with its own
  file and name, whose agents start fresh rather than resuming the
  conversations that spyc still has open, and which leaves that spyc's
  scope claims alone. The copy starts your shell too. Any other
  program, a `make watch` say, still runs in that spyc, so its tab isn't
  started: it says this is a copy and where the original may still run, and
  `^a R` starts it. Nor is an agent's tab whose command gives it a prompt
  or runs it once, `claude "fix the tests"` or `claude -p` say, since the
  original has sent that prompt already: the tab says the original runs
  here and that `^a R` sends any prompt again. A command that
  starts a cloud session, `claude --cloud`, isn't started either. A word
  spyc can't tell from a prompt, one after an option it doesn't know, holds the
  tab too. So does a command that goes to one of the agent's own sessions,
  `claude attach` or `zot --continuous` say, which the original may have open.
  An agent with only options, `claude --model opus` or `claude
  --add-dir ../a ../b`, starts fresh with them, but without the name of a
  session, so `zot -s NAME` starts as `zot`. A copy of a session saved on another machine (below)
  holds the agents you opened back as well. A session whose spyc died while it moved a project
  or tab out comes back without what moved, which the new session's spyc
  has, and the restore's message says how many tabs it left and names the
  session and pid of the spyc running them. A `running` row is checked again
  when you pick it: if the spyc that
  had the session has ended since the picker opened, the session comes back
  whole and takes its jars back. A jar that still names a spyc that has
  ended as its owner is taken back once it says that spyc has gone; its tab
  says so meanwhile.
- **Two restores at once** — when two spycs restore the same session at
  the same moment, only one takes it as its own. The other restores a copy,
  as of a running session (above): your shell starts, and your agents
  fresh, but no other program of its tabs, and it says which spyc took the
  session.
- **A session spyc can't claim** — a restore first notes, in spyc's state
  folder, that the session is its own. When it can't, the folder read-only or
  its disk full say, it can't tell whether another spyc took the session too,
  so it restores a copy and says why. Nothing starts there beside a program of
  the original that still runs, or may: your shell and your agents wait for
  theirs to end too, and `^a R` on such a tab says that it still runs, and its
  pid. That program is the original's, so nothing there offers to end it or to
  take it back, not even the pop-up about jars no spyc owns. Once
  it has ended, `^a R` starts the tab. To have the session itself back, quit,
  and run `spyc -r` once spyc can write there.
- **Checking a session's jars** — the picker asks each session's jars as it
  opens, and a row says `checking` until they answer; picking it then waits
  for them, saying so, while the picker stays drawn. A jar slow to answer,
  as on a busy machine, or that hasn't yet seen that its spyc died, is asked
  again for up to 20 seconds while the row still says `checking`. A jar
  whose socket turns the picker away at once,
  with nothing there to hold its lock, isn't waited for. One that still
  doesn't answer is left alone: its
  row says `no answer`, and restoring the session leaves that tab out
  rather than take its jar or start it again. The restore is then a copy,
  and the session keeps that tab saved, so a later `spyc -r` can try it
  again. The copy keeps it too, unopened, as session info shows, so `^d`
  or `:upgrade` hands it on with the copy and the spyc that takes it
  takes the jar back. When the session's own jar is the one that doesn't answer, spyc
  can't tell whether a spyc still runs there, so the restore leaves every
  tab of the session out in the same way, rather than start any of them
  fresh.
- **Conversations another spyc is in** — whichever session you restore,
  a tab that would resume a conversation another running spyc's agent is
  in starts its agent fresh instead, leaving that spyc its scope claims,
  and the restore's message counts those tabs. So restoring a session
  twice, once as a copy and then again, doesn't put two spycs in one
  conversation. A tab whose agent still runs in
  its jar, as after a crash, comes back with that agent instead, whatever is
  known of its conversation. The other spyc's save is a couple of seconds
  behind it, and names an agent's conversation only once spyc has matched it,
  so a restore at the very moment it starts can miss it; an agent started
  inside a shell tab isn't seen at all.
- **Tabs that can't be rebuilt safely** — a tab the restore would refuse,
  such as a codex started with a prompt, stays unopened even when it would
  start fresh, so its prompt is never sent twice. A copy of a session
  keeps those tabs unopened too, and leaves their programs to the original:
  closed and opened again, or handed on by `^d` or `:upgrade`, it takes none
  of them back.
- **Sessions saved on another machine** — where your home is shared with
  another machine, or with a container beside this one, the list marks a
  session a spyc saved there with that machine's name and says spyc can't
  see whether it still runs there (`saved on HOST, another machine`).
  Choosing one asks what to do with it:
  - `t` takes it over, when it no longer runs there: it comes back as it
    was, its conversations resumed, and from then on it is this machine's.
    Its jars are checked first, as a pick's are, saying so: a jar that
    doesn't answer is left out and kept saved, as above, and a tab whose
    jar a program on this machine holds comes back `[detached]` and stays
    saved, so a later `spyc -r` takes it back once that program lets go.
    While its jars are checked the list stays up, showing that session
    alone; closing it drops the take-over, and `spyc -r` restores the
    session once this spyc has quit.
    A container restarted without a machine id reads its earlier run as
    another machine's, so this is how it gets its session back. Only one
    spyc can take a session: another that tries, or that was asked before
    the session was taken, is refused and told which spyc took it. If that
    spyc stopped before it finished, a later `t` takes the session. If a
    spyc on another machine claimed it, spyc can't tell whether that one
    still runs: the question names the machine and when it claimed, and
    `t` takes it over anyway. A claim made after you were asked is never
    passed: `t` asks again, naming it.
  - `c` restores a copy, when it may still run there: the other machine's
    saved session and jar tokens stay as they were. A copy starts fresh a
    tab whose command spyc built itself (`F9`'s `claude --resume`), and
    starts your shell: a tab whose command is exactly your `$SHELL` on this
    machine, or its bare name (`zsh`), with nothing else on the line. What
    a copy starts by itself runs from this machine's environment: your shell
    starts as your `$SHELL` path, which the tab then keeps as its command,
    and a tab spyc built finds its program on spyc's own `PATH`, never on
    one the project saved with `:setenv -p` there. These tabs, and what
    `^a R`, `:hooks on!` and `^a F` start from them, get this machine's
    environment and none of the variables the project saved there
    (`PATH`, `HOME`, `ENV`, `ZDOTDIR`, `BASH_ENV` and every other), and
    run through your `$SHELL` here, which is also their `SHELL`. The
    copy's project has none of those variables, and the copy saves this
    machine's environment for it, so restoring the copy's own session later
    brings none of them back. A program spyc can't find here isn't
    started. It
    holds every other tab, whatever its command, `zsh -l`, another shell and
    `claude --model opus` included, since it may still run there:
    it says this is a copy and where the original may still run, and `^a R`
    starts it. Only `^a R`, or `:start-held` below, starts it: `^a F` on it says to press `^a R`
    first, and `:hooks on!` leaves it as it is. `^a R` starts the saved
    command exactly, argument for argument, with every variable the project
    saved there, its `$SHELL` included: for an agent that continues its conversation, which the
    original may still be using, as its tab says. A fresh agent is a new tab. The copy saves that tab as not started, so it
    stays so, saying the same, wherever the copy comes back: `-r` after
    it quit or crashed, its own session jar, `Space j` or `:attach`.
    Once `^a R` has started it, it is saved like any other tab.
    `:start-held`, also in such a tab's menu (`^a .`), starts every held tab of the project in view
    at once, as `^a R` would each. It asks first, naming each command, since each may do again what
    the original did: `y` starts them, any other key none. A tab whose jar may still hold its
    program is left to its own `^a R`, and counted. Other projects' held tabs stay held.
  - `Enter` or any other key starts a new session.

  Such a session is never dropped to keep the list at 20. A session
  restarting in its own jar has no one to ask, so it doesn't restore one:
  it says where it was saved. A session or tab jar whose name the other
  machine's spyc keeps a token under isn't started here, and spyc says
  which machine keeps it. A session a spyc older than this one saved
  doesn't say where it ran, and comes back as it always did, so a home
  shared with a machine still on an older spyc isn't protected.
- **j/k navigation** — browse sessions with highlighted cursor row.
  Enter to restore, n for a new session, 1-9 for direct selection.
- Capped at the 20 most recently saved sessions. A session you restore
  keeps its place by when it was last saved, not when it was created, and
  one restored only in part keeps what was left in it. A session whose file
  is dated more than an hour ahead of the clock goes before the others that
  hold something.
- A session with nothing in it to bring back, as one whose only background
  task ended by itself, never pushes out one that has something: it goes
  first, once there are more than 20. One with a name you gave it, a tab, a
  split, picks, a filter or anything else of yours is never taken for empty,
  but for a directory you went to: that alone counts as nothing.
- A quit leaves no session in the list when background tasks, which it ends or
  which ended before it, are all that session ever had to bring back. One you named or restored, or with
  a second project, a closed one, a tab, a split, picks, a filter or anything
  else of yours, stays in the list, and the last line says it is saved. A session
  you detached with `^d` stays too, whatever it had.
- **A session a later spyc saved** — back on an older spyc, a session
  holding a value this spyc doesn't know still lists and restores: an
  `:agent hud` mode it doesn't know leaves your config's, a scope claim's
  intent it doesn't know shows as unknown, blocks no merge and is saved again
  as it was, and a tab of an agent it doesn't know restores
  without resuming it.
- **Agent session resume** — for tabs running `claude`, `codex`,
  `agy`, or `zot`, quitting spyc and launching with `spyc -r`
  will restore. A claude tab resumes its own conversation (spyc types
  `/resume <id>` into a fresh `claude`); one saved before its first
  message restores as a fresh `claude`, since there is nothing to resume
  yet. A codex tab resumes its own session (`codex resume <id>`) even if
  it was still working at quit. An agy tab resumes its conversation
  (`agy --conversation <id>`); one with none restores as a fresh `agy`, since agy's
  `--continue` would take whichever conversation was newest, possibly
  another tab's. A `zot` tab goes back to the session its command names
  (`zot -s NAME`, `zot --session PATH`). spyc can't always tell which codex
  session is a tab's when several codex tabs are open in one directory, unless
  you trust spyc's hooks in codex. A codex tab whose session spyc
  never learned, and any other zot tab, start fresh, since the last session
  in their directory may be another tab's: the restore's message counts them,
  and `/resume` in codex or `/sessions` in zot goes back to one. How each agent
  is resumed: [`docs/HARNESS.md`](../HARNESS.md).

## Detaching and attaching

`^d` (or `Space d`, or `:detach`) leaves spyc running and frees your terminal, the way
detaching from `screen` or `tmux` does. From the agent pane `^d` goes to the tab's program, so
there it's `^a Space d`. Your agents keep working, spyc keeps answering their tools, and notifications
still arrive. `spyc attach` brings the same spyc back, in this terminal or another, over SSH
or at another size: `spyc attach NAME` takes a session by the name spyc shows (such as
`CORIANDER_CLOVE`), and with no name it takes the one no other terminal has, or lists them and asks which.
With none running, it says so and what to do. It names `spyc -r` when a saved session's programs
still run in their jars, as they do after you quit the terminal a spyc not in a jar of its own ran
in, and when a saved session can start its programs again, as after a reboot; with
nothing saved, it says to start `spyc`. Asked by name for a session with nothing running, it says
that `spyc -r` restores it, also while other sessions run.

You needn't have detached first. When the terminal spyc ran in has gone, a window closed or an SSH
connection dropped, `spyc attach` takes the session over: its tabs' programs run on untouched, and one
that ended meanwhile isn't started again.

A session that another terminal has, whether spyc was started there or attached there, stays there:
`spyc attach` says so and changes nothing, and `spyc attach -d` (`--detach`) takes it, as `^d` there
would. That terminal goes back to its shell and says that the session went and that
`spyc attach -d NAME` takes it back. A terminal whose SSH connection hangs, or whose computer sleeps,
still has its session as far as the machine spyc runs on can tell, so there too it takes `-d`. With no
name, a session no terminal has comes first, and a line names those open in another terminal and gives
the command that takes one: on spyc's status line as you arrive, and in your terminal once you detach.
A status line too narrow for the whole command leaves it out, and `:events` has it.
With `-d` and several, it lists them all and asks. Two of
one name are listed with their folders and when they were saved.

From a terminal spyc was started in and never detached from, `-d` changes nothing, and says why, when a
tab runs outside a jar or is still starting, a `^d` or `:upgrade` typed there waits for one, an archive has changes you haven't written, a copy or other work on files is
still running, a program hasn't read all of a paste, an editor or a `$` shell has that terminal, that
spyc is suspended (`fg` it first) or it is an older one that can't be asked. Anything being typed there
as the session goes isn't kept, and that terminal says so.

Keys you type as it attaches reach spyc once it is ready.
If an attached session's spyc crashes, or its jar is killed, `spyc attach` gives your terminal
back, says the session ended and names `spyc -r`, which brings it back with its tabs' programs still
running.
For a session that last ran on another machine sharing your home, it says which.
`spyc attach` needs a terminal: `ssh HOST spyc attach` gives it none, so use
`ssh -t HOST spyc attach`. Over SSH, `ServerAliveInterval 30` for that host in your `~/.ssh/config` keeps an idle connection from
being dropped. From inside spyc,
a pane or a shell spyc started, `spyc attach` refuses, since the session would show inside
one of its own panes; `spyc attach --force` attaches anyway. A terminal that turns out to be a
tab of the very session it attached to, as through `ssh localhost`, is detached again and
says so. Your tabs reach the SSH agent
of the terminal attached now: after you attach from a new SSH login, an agent's `git push`
uses that login's agent, though the program started under another. A tab spyc can't give its
own way to the agent, as where the path would be too long for a socket's, gets a flash saying
why and uses the agent spyc started with. spyc draws for the terminal attached now as well:
images in the protocol it has, its [colour depth](../config/colour-depth.md), and titles,
notifications and copies passed through tmux when, and only when, you attach from inside tmux.
Notifications and copies
(`yf`, `yd`, `yp`) go to the terminal attached now, as `[notify] desktop_via` and `[clipboard] via`
route them: through it over SSH, and with none attached, to this machine's notifier.

The first `^d` moves spyc into a jar of its own and frees your terminal like any other,
printing the name `spyc attach` takes. Your tabs come with it, their programs
untouched, an agent that was waiting on you still shows it, and each column's cursor, picks and
filter come back, but what `spyc -r` doesn't keep (open pagers, a `/` search) starts afresh.
A tab whose program has ended comes back ended, `[exit unknown]`: it isn't started again, and what it
last showed and how it ended aren't kept. `^a R` starts it. So it is with `:upgrade`,
`:detach project` and `:attach`; `spyc -r` after a quit starts every tab again.
Changes to an archive you haven't written don't come along either, so with some it asks before
it detaches (`[y/N]`): answer no, and `:archive write` keeps them. In its own jar spyc keeps them
through every `^d`, and asks nothing.
Nor does a copy, a move or other work on files that is still running: it runs in this spyc, and
would be cut short. It asks about that too; answer no, and detach once it is done. In its own jar
spyc goes on with it.
It asks the same way, naming the tab, when a program hasn't read all of a long paste: its
jar holds what the program's terminal has no room for, and drops it as this spyc goes. Answer
yes, and spyc gives the program up to 40 seconds to read the rest. A program that reads nothing
is left after 2 seconds, and so may one be that reads slowly, such as a shell running the
commands you pasted one by one. spyc names on the terminal each program that hadn't finished, and
what it hadn't read may be lost. A few lines typed ahead of a busy program are kept, and it
doesn't ask about them. From its own jar `^d` loses none of it, and asks nothing.
A tab still starting needs no second `^d`: `^d` and `:upgrade` wait for it, the status line saying
for which, then go on by themselves if you did nothing meanwhile. `Esc` or `^c` in the file list or
the pane stops the wait, and nothing has changed. In its own jar `^d` waits for nothing, and `:upgrade` only for a tab still
being taken back from a spyc that runs on. You
can work on meanwhile, and then nothing goes by itself: after a key, a paste or a click, spyc stays
once the tab has started, says which one did, and `^d` detaches. What you type as it goes keeps it
here too, and reaches the program you typed it to. `^d` in the file list during the wait has it go
by itself again. A tab opened or restarted meanwhile is waited for too, and one that fails to start
comes along ended. A Claude that isn't back in its conversation yet isn't waited for: spyc says so at once, as below. One you close is waited for until its start has given up, which is at once unless
the machine holds it up. A question on the screen is answered first, and `:q` quits.
After 60 s spyc stops waiting, stays as it was and names the tab: close it, then `^d`.
`^d` and `:upgrade` don't end an editor (`V`), or anything else open above the pane or in column
`b`: they say what is open, in whichever project, and to close it first. From its own jar `^d` ends
neither, and refuses nothing.
When spyc can't save the session or start its jar, `^d` says why and spyc stays as it was, its
tabs with it; `:upgrade` does the same when it can't save the session.
After that, detaching and attaching don't change anything in spyc. Every tab must run in a jar
to detach; spyc says which one doesn't. An `[exited ?]` tab outside a jar counts too while its
program may still run, since detaching would end it: close the tab first. One whose program has
ended doesn't. `:upgrade` refuses for the same tabs, and in a session's own jar too, where `^d`
doesn't: restarting spyc ends what runs outside a jar. A tab in another project is named with its
project. A Claude started again in its conversation, as `^a R` and `spyc -r` do, is typed its
`/resume` about 2 s after its start, and spyc sends Enter again while Claude hasn't taken it: until
then, some 8 s at most, `:upgrade`, the moves below and, outside a session's own jar, `^d` say that
the tab isn't back in its conversation yet, and work a moment later. In a session's own jar
`:upgrade` stops waiting for a restored Claude that still hasn't started after 12 s. If it starts
later, type its `/resume` yourself. A Claude you moved to the background before it had its `/resume`
holds nothing up either: spyc says, on the terminal and in `:events`, which `/resume` to type once
you bring it back.

A session's spyc starting in its jar (as `^d` or `:upgrade` hands the session over) waits for
that jar to answer for as long as the jar runs. After 20 s with no answer it says so on the
terminal, naming the jar and its pid, and that `^C` stops waiting; when the folder the
jar's socket is in is open to other users, which spyc won't connect through, it says that
instead, and goes on once you close it. `^C`, or a terminate signal,
stops the wait: spyc says the jar still runs, or that it can't tell, and that `spyc attach NAME`
reaches it, and exits having started nothing, the jar left as it was. When the jar answers but won't
take its spyc, or another session has the name by then, spyc says so and exits having started
nothing. Your tabs run on, and `spyc -r` brings the saved session back.

`:upgrade` moves the session to a spyc you've installed since this one started (`make install`,
or a package update), and says so when there's none. In a session that runs in its own jar,
spyc restarts in place: your terminal stays attached, with a line saying so until the new spyc
draws, your tabs come back with their programs untouched, and what `spyc -r` doesn't keep starts
afresh. In a plain spyc, `:upgrade` is a `^d` whose jar runs the new spyc. Either way it asks
first when an archive has unwritten changes, or a program input it hasn't read, what you typed into a
tab still being taken back included, which it would drop, or when a copy, a move or other work on
files is still running, which it would cut short.

If the spyc installed is older than the one running, as after you put an earlier release back,
`:upgrade` says so and asks before it moves the session to it. Only `y` moves it; any other key
stays, and one typed before the question shows does neither. spyc asks the installed one its version first: one slow to answer, as a new binary can be
on macOS, is waited for, and one that can't run is refused, saying why. The same version built again counts as an upgrade.
With unwritten archive changes too, it asks about those next.

A plain `^d` doesn't ask about an older one: the session goes to it. From
3.0.0 on, an older spyc leaves a newer one's tabs running as they are, and says so once.
3.0.0-rc.1 doesn't check: it moves each tab to its own build at once. The programs run on either way.

`spyc attach` notices a session whose spyc is older than
the one installed where it runs from, and asks whether to upgrade it before you attach. When the
one installed is the older of the two, it says so, and no is the default; otherwise yes,
the default, is an `:upgrade`. When that spyc can't upgrade (no newer spyc where it runs from,
a tab outside a jar, a tab just moved there and still being taken back from its jar, an
archive with unwritten changes, a copy or other work on files still running, or a program that hasn't read all its input), `spyc attach` says why and attaches to it as it is. A tab still being taken back is waited for a
moment first, and `:upgrade` there waits for it as above. It says why too when an `:upgrade` typed there is under way already. When that spyc doesn't answer in time, it may be upgrading
all the same: `spyc attach` says so and leaves without attaching, and `spyc attach NAME` a moment
later reaches it. When it can't reach the session's spyc while the session runs it, or that spyc
doesn't answer, which happens as it restarts, it says so and waits for it before it attaches, whatever spyc you attach from.
A spyc that says it will upgrade begins once that answer is sent; `:events` says so if it may not have arrived.
When it can see that the spyc is restarting for an upgrade, it waits for as long as that takes, on a
busy machine too, saying after 20 s that it still does, and `^C` stops the wait. Otherwise, if it still can't reach it after a while, it
leaves without attaching and asks nothing, and `spyc attach NAME` a moment later tries again. The
same goes once you've said yes and the upgraded spyc hasn't come up. It looks
again just before it attaches, so a session that starts restarting while you answer its question,
or while `spyc attach -d` takes it from another terminal, is waited for the same way. A
session whose spyc is busy in a `$` subshell or your editor still answers, so you can attach
to it, with `-d` when another terminal has it, and end the subshell or the editor there. If the
session's spyc ends instead, its new spyc failing to start, `spyc attach` says that `spyc -r`
brings its tabs back.

`:detach project` takes one project out of spyc and leaves it running as a session of its
own, under a new name that spyc shows: the project in view, or `:detach project NAME` for
another open one. Its tabs keep running, its agents keep spyc's tools and their scope claims,
and an agent that was waiting on you still shows it. An agent's first spyc call after the
move is answered by the new session's spyc, with no error. `spyc attach NAME` reaches the new
session. While the new session's spyc starts, keys are dropped, as they are for `^d`; when
it can't start, spyc says why and the project stays, its tabs with it, and its agents' spyc
calls are answered here again. The only project open
stays (`^d` detaches all of spyc), and so does one with a tab outside a jar, a tab still
starting, an editor open (spyc names its file), or a program that hasn't read all its input. Where a dropped link to
[another host](pane.md#tabs-on-a-remote-host) lost some of a tab's input, or a tab's jar went for
good before it had a paste, spyc says so once, and the same command again goes ahead. A copy or
other work on files that the project started goes on here.

`:attach` lists the other sessions running, each with its projects and whether a terminal is
attached to it. `:attach project NAME` brings that session's projects into this spyc, beside
yours, their tabs running on and their claims and waiting agents with them, and that session
ends.

A detached session comes at once. When another terminal has the session, or spyc can't tell,
spyc asks first and says how many projects and tabs it holds. `y` brings it here, and that
terminal is let go, told where the session went; any other key leaves it there. A terminal whose
computer sleeps or whose SSH connection hangs still has its session. If the session changes while
the question is up, as when yet another terminal takes it, a `y` brings nothing and spyc says why;
the same command asks again.

`:attach project` is refused while one of its projects is open here
too, or while it has a tab outside a jar, an editor open, a program that hasn't
read all its input, a copy or other work on files still running, or an archive with unwritten changes (`:archive write` or `:archive discard` there first).
A tab still starting there is waited for, up to 10 s, then refused for too; its status line says
so, and `Esc` in its file list refuses. Anything typed there meanwhile refuses it too, once the tab
has started: ask again. When that
session's spyc can't confirm that its answer reached yours, it keeps its session, every tab
still running in it, and says the handover wasn't confirmed; yours takes nothing and says why,
and `:attach project NAME` can ask again. Until yours has taken the session, `spyc -r` marks it
`running` and restores only a copy, and another spyc's `:attach` of it is refused.

`:detach tab` does the same for one tab: the active one, or `:detach tab N` for tab N, counted
as `^a 1` counts. The tab's program keeps running in a new session of its own, with its
agent's tools, its scope claims and whether it was waiting on you, and its project stays here.
Its agent's first spyc call after the move is answered there, with no error.
The session holds a copy of the project with that tab alone, so `spyc attach NAME` shows it
where it was. `:attach tab NAME` brings that session's tabs into the project you're in, after
your own, and the session ends; it asks first as `:attach project` does. A tab outside a jar, still starting or already ended, or whose program hasn't read all its
input, can't be detached, and `:attach tab` takes only a session with one project: `:attach project` brings
the rest. One opened there a moment before opens here as a project of its own, beside yours.

`Q`, `ZZ` and `:q` quit as before, ending the session's tabs, its background tasks and a running
`!` command. Each program is asked to end, then killed if it hasn't after a moment, and one still
starting or being taken back from its jar is ended too, which spyc says on the terminal. The
programs of a `!` command that joins several (`make && ./run`) aren't asked when your shell is
bash or zsh: they are killed after that moment. The program of a tab closed just before is waited
for the same way, by `^d` and `:upgrade` too, and spyc names one it couldn't see end. They
ask about a copy, a move or other work on files that is still running too, which would be cut short. While
something would end, their warning says that `^d` detaches and keeps everything running, when it
would. An editor still open is named there too, and has `:q` ask even with nothing else running.
`spyc shutdown` does the same
from outside the session, attached or not. With no name it takes the one session that runs in a jar of its
own, or asks which when there are several, those open in another terminal among them. It lists
the tabs and tasks that end with it and the archives whose unwritten changes it would drop, and asks
first (`-y` doesn't ask, and says afterwards which changes it dropped). An archive changed
after the question is kept, as [Archives](archives.md) says. Like `spyc attach`, it refuses to run
from inside spyc, a pane or a shell spyc started; run it from a terminal outside spyc. While the
session's spyc restarts for an `:upgrade`, it can't be reached: `spyc shutdown` says so and ends
nothing; run it again a moment later. When a program runs on all the same, as one can when the spyc that a `^d` just detached still holds its
tab, or when the session's spyc is killed as it ends them, the shutdown says so, and that `spyc -r`
brings the session back; when a tab's jar doesn't answer, it says that its program may still run.
Either way it exits with an error. The session is saved, so `spyc -r`
can bring it back, its programs started afresh, and its name is free for it as soon as
`spyc shutdown` returns, which says so in the rare case that the jar holds the name a while longer. `^D` detaches too: most
terminals send it as `^d`. A session renamed with `:name` while it runs in its own jar
keeps the name it started as too: `spyc attach` finds it by either.

`spyc attach` and `spyc shutdown` reach a session with a token kept in spyc's state. When that is
gone while the session runs, both say so and name the spyc to `kill`; `spyc -r` then brings the
session back, as it does after a crash.

A detached session outlives the terminal it started in, but on some systems not your login:

- **Linux with systemd.** When systemd-logind's `KillUserProcesses` is on (set in
  `/etc/systemd/logind.conf`; systemd's own default is `yes`, and distributions differ),
  logging out ends every process you started in that login, the session and its agents among
  them. To keep spyc past a logout, start it under your user's service manager rather than the
  login, `systemd-run --user --scope spyc`, and turn on lingering, `loginctl enable-linger`,
  so that manager keeps running once you have logged out.
  `loginctl show-user "$USER" --property=Linger` says whether lingering is on.
- **WSL.** Windows stops a WSL distribution that has sat idle for `instanceIdleTimeout`
  (15 s by default), and on Windows 11 its virtual machine after `vmIdleTimeout` (60 s), so
  closing the last terminal on it can end the session and its agents. Keep a WSL terminal open
  while you are away, or set `instanceIdleTimeout = -1` under `[general]` in
  `%UserProfile%\.wslconfig`.

After either, `spyc -r` brings the session back from its last save, its programs started
afresh.

### Attaching over SSH

`ssh -t host spyc attach` reaches a session from another machine: `-t` gives the
command a terminal. When your last connection dropped and the host hasn't noticed yet, its terminal
still has the session: `ssh -t host spyc attach -d` takes it.

To give a key that can do nothing else, add it to
`~/.ssh/authorized_keys` on the machine spyc runs on with a forced command, naming spyc by
its full path, since a forced command may not see the `PATH` your interactive shell sets:

```
command="/home/you/.local/bin/spyc attach -d",restrict,pty,agent-forwarding ssh-ed25519 AAAA… spyc-attach
```

`restrict` turns everything off, and `pty` and `agent-forwarding` turn back on what an
attach needs: a terminal, and your SSH agent for your tabs' `git push`. A login with that
key attaches to the one session running, or asks which. It can add no flag of its own, so the
command has the `-d`: without it, that login is refused whenever another terminal has the session,
as one whose connection dropped and hasn't been missed yet does.

On macOS, access to devices on your local network belongs to the app a program was started
from. A session started from a terminal app keeps that app's permission, so once the app
quits, your tabs may lose that access (`No route to host`). Start a session you'll keep
from a terminal you keep running.
