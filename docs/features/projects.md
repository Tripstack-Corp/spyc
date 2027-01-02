# Projects and sessions

Part of spyc's [feature reference](../../FEATURES.md). Workspace-level commands, several open projects, and saving and restoring a session.

One spyc can have several projects open. It saves them all as a session, so you can quit
and come back to them, or leave them running and connect again from another terminal.

- A **project** is a directory you work in, with its own columns, tabs and settings.
- A **session** is your open projects with their tabs and columns, saved under a name
  such as `SAFFRON_CUMIN`.
- A **jar** is a small process that holds one program, so the program runs on if spyc
  ends. Each tab's program has one, and spyc itself can run in one too. See
  [Tabs in jars](pane.md#tabs-in-jars).

Other words are in the [glossary](../GLOSSARY.md).

## Global menu (leader)

The leader is the key that opens the menu for worktrees, projects and the session. It is
**`Space`** in the file list and **`^a Space`** in the pane, where a plain `Space` goes
to the program. Wait after it, and a popup lists what can follow.

| Key | What it does |
|---|---|
| `Space w l`, `Space w n`, `Space w d` | List, make or delete a worktree, as `W l`, `W n` and `W d` do in the file list |
| `Space p` | Goes to the project home |
| `Space P` | Makes the current directory the project home |
| `Space n` | Opens a directory as a project and goes to it |
| `Space x` | Closes the project in view |
| `Space j` | Lists the open projects, and those closed lately |
| `Space Space` | Goes to the project you were in last |
| `Space 1` to `Space 9` | Goes to that open project |
| `Space ]` and `Space [` | Go to the next or the previous project, and round again |
| `Space !` | Goes to the agent that needs you, in any project. In the pane, `^a !` does too |
| `Space b` | Opens the agent board |
| `Space m` | Opens the make menu, to run a target of a Makefile |
| `Space s` | Shows session info |
| `Space d` | Detaches, as `^d` does in the file list |
| `Space ?` | Opens the help |
| `Space a` | Opens the about page |

The leader has the commands that make sense from anywhere. Those that act on the file
list, such as git, picks and sorting, are on `g` and on letters of their own. `gw` still
goes to the root of the worktree.

## Projects

Each project has its own columns, tabs, settings and project home.

### Open a project

**`Space n`** asks for a directory and opens it as a project. It offers the root of the
worktree you are in, or else the project home, or else the column's directory. Inside an
archive, that last one is the directory that holds the archive. `Tab` completes, `~` and
`$VAR` work, and a relative path starts from the column's directory.

spyc reads the project's `.spycrc.toml` as if you had started spyc there, and opens its
`[pane] tabs`. If that list is in the project's own file, spyc asks first.

Your own settings for a project go in a file under `~/.config/spyc/projects/`, whose
`home` says which project it is for. It wins over the project's file, its tabs open
without asking and its file name becomes the project's name
([per-project files](../config/projects.md)).

A directory belongs to one open project. So `Space n` on another project's directory
takes you to that project, and says so when it is the one you are in.

### Close a project

**`Space x`** closes the project in view and takes you to the one you were in last, or
else to a neighbour. Closing ends its tabs and editors. So spyc asks first while one of
them still runs, or while the program of a tab marked `?` may.

- The scope claims of its agents go, and an agent that was waiting for one is answered.
- A copy or a move that the project started goes on. If it fails, spyc still says so and
  names the project.
- spyc keeps the project as it was, tabs and all, so `Space j` can open it again. If a tab
  was still starting as you closed the project, spyc ends that tab first. Until it has,
  spyc says so and doesn't open the project. Try again in a moment. A tab on another host
  never holds that up, however long its host takes to answer. Once the project is open again,
  the tab asks the host what became of its program.
- You can't close the only open project this way. `:q` quits.
- From inside an editor, spyc says to quit the editor first, since closing would end it.

### List projects and open a closed one

**`Space j`** lists the open projects with a number, their tab count and their home. The
one you are in is highlighted. Below them, dim, are up to five projects closed lately,
newest first. Each shows the tabs it saved and when it closed, such as `closed 5m`,
`closed 3h` or `closed 2d`.

| Key | What it does |
|---|---|
| `j` and `k`, then `Enter` | Goes to an open project, or opens a closed one again |
| `1` to `9` | Does the same for that number |
| `K` and `J` | Move the highlighted open project up or down |
| `/` | Searches |
| `H` or `F1` | Explains the list and its keys |
| `q` | Closes the list |

A closed project comes back beside the others with its columns, tabs and split as they
were, and you go to it.

- A tab starts a fresh conversation when an agent is already in its old one, in another
  spyc or in one of your tabs here. The message says how many did.
- Opening it again doesn't start the project's `[pane] tabs`. `Space n` does, since it
  opens the project afresh and takes it off the closed list.

The closed projects are those you closed here, and those that a spyc which has since
quit had open or had closed. The list leaves out:

- a project that is open here or in another running spyc. A session
  [saved on another machine](#a-session-saved-on-another-machine) counts as running.
- a project whose directories have all gone
- the projects of a session that spyc 2.2 saved, since that can't say whether its spyc
  has quit. `spyc -r` brings those back.

If you open the list from inside an editor, it has the keyboard until you close it.

### Change the order

Projects are in the order you opened them. **`:order N`** moves the one you are in to
place N, and the others move along. You can also drag its label along the status bar
([Mouse](mouse.md)). `Space j`, the status bar and the saved session all use this order.
`:order` alone shows it.

`Space Space`, `Space 1` to `Space 9`, `Space ]` and `Space [` do nothing while only one
project is open.

## Go to the agent that needs you

**`Space !`**, or **`^a !`** in the pane, takes you to the agent that needs you, in
whichever project it is. Press it again for the next one. It takes them in this order:

1. the agent that has been blocked on you longest
2. a tab whose program reported an error
3. an agent that finished while you weren't looking

It passes over an agent that you suspended with `^z` or put off for later.

spyc goes to the project and the tab, puts the keyboard in the pane, and opens the pane
if it was closed or zoomed away. A message says why the agent needs you, such as "tab 2:
permission: Bash" or "tab 1: finished". The tab's menu (`^a .`) shows the reason too,
but not for a finished turn that you have in view.

When no agent needs you, it says "nothing needs you". If you have put some off, it says
"nothing else needs you (2 for later, Space b)".

It keeps coming back to a tab that failed until you press `Enter`, `Esc` or `^c` there,
or until its program ends or reports something else. It works with one project too,
across its tabs.

### The agent board

**`Space b`**, or **`^a Space b`** in the pane, lists every agent of every open project
in four groups:

- **Needs you**: the agents `Space !` goes to, in the same order.
- **Later**: those you put off with `<`.
- **Working**: those at work (`●`), and those waiting for their own background work
  (`○`).
- **Nothing new**: the rest, which are idle, finished and seen, suspended or ended.

| Key | What it does |
|---|---|
| `j` and `k` | Move from agent to agent, and on to the [threads](#read-a-whole-result) under them |
| `Enter` | Goes to the agent, as `Space !` would, or opens the thread |
| `u` | Shows all that the agent has [posted](#what-an-agent-says) |
| `x` | Takes the [thread](#read-a-whole-result) under the highlight off the project's board |
| `s` | Marks a finished turn as seen |
| `<` | Puts the agent off for later, or brings it back |
| `/` | Searches |
| `H` or `F1` | Explains the board, its marks and its keys |
| `q` | Closes the board |

The row under the keys names the columns: `agent`, `tab`, `for` (how long it has been so) and
`state`. With the highlight on a [thread](#read-a-whole-result) it names a thread's.

Each row has the agent's mark, its tab's name and where it is. Rows under **Nothing
new**, and rows that say `tab closed` or `ended`, have no mark. `web:2` is tab 2 of the
project `web`, and with one project open you see `tab 2`. Then come how long it has been
so, why, and the git branch it works on. An agent in a worktree other than the project's
has that too: `feat/login in web-login`. A `▲` before a name says that the tab is on a
[production host](pane.md#production-hosts). In a narrow window the names are cut, then the
worktree goes, then the branch. Last comes [what the agent says](#what-an-agent-says), if
it has posted anything. It takes the room of the branch in a narrow window.

An agent that finishes again before you have looked shows the age of its last finish,
and keeps the place that its first one gave it.

| It says | The agent |
|---|---|
| `permission: Bash` | asks to use a tool, with what for when [`[notify] blocked_detail`](../config/notifications.md) is on |
| `question`, `plan` | asks you a question, or has a plan for you to approve |
| `error: rate limit` | stopped on an error |
| `error` | runs a program that [reported one](pane.md#report-a-state-from-a-script) itself; its mark is a red `✕` |
| `finished` | ended its turn; under **Needs you** until you have looked at its tab |
| `needs you` | is blocked, and didn't say on what |
| `waiting: 2 shells, 1 helper` | ended its turn with work running that will wake it |

A waiting agent can say how much runs in the background, after its own note if it gave
one: `waiting: CI · 1 shell`. A helper is a subagent. Anything else counts as
`1 other task`, or as `1 background task` when there are no shells or helpers. You see
only the number, never what the work is. Claude Code gives it as its turn ends, so it
goes when the next turn begins. Antigravity gives it all the time. Codex gives none.

### What an agent says

An agent can post a line to you and the project's other agents, with spyc's [`post_to_board`](agents.md#say-how-it-is-going)
tool: what it is starting, a result or a question. Its row shows the latest one, after
`says:`, or `asks:` for a question. Those are the agent's words, and spyc hasn't checked
them. A post never moves the row, changes the mark or notifies you.

**`u`** opens all that the highlighted agent has posted, the latest first, with the time
and the kind of each. Each further row of a long one starts with `>`. `q` goes back to the
board. For what came since, press `u` again.

- You can't answer from the board. A question says `(answer in its tab)`, until the
  agent posts something else: press `Enter` and type your answer there.
- In a narrow window the row cuts a long post, or leaves it out. `u` shows it whole.
- A tab in which spyc knows of no agent is on the board once something in it has posted.
  Its row says `posted`.
- An agent's posts stay with it when you restart its tab with `^a R`, detach (`^d`),
  upgrade spyc with `:upgrade` or quit and come back with `spyc -r`.

### Read a whole result

An agent can post more than a line: a whole result, or an answer to an earlier post. Under
the agents, `Space b` lists what is on the board of the project you are in, one row for
each thread. A thread is a post and all the answers to it. The one last posted in comes
first.

```text
The board of web (2 threads)
 #44   1m  codex web:3  question  keep the old name?                          no answer
 #38   2m  codex web:3  result    the CSV reader is done, 3 files     6 pages, 2 answers
```

After the number come how long ago the thread was last posted in, who began it, the kind of
its first post and its title. In a narrow window the place goes first, then the pages, the
kind and the name.

`Enter` opens the thread on a page of its own: its first post, then each answer, oldest
first. A long text shows only its start there.

| Key in a thread | What it does |
|---|---|
| `j` and `k` | Move the highlight |
| `Enter` | Opens the whole text of the post under the highlight |
| `x` | Takes the thread off the board |
| `+` | Lets six more answers come in a [thread that stopped](#a-thread-that-stopped) |
| `q` | Goes back |

On a text's own page you can search, copy and save it, as [in any other](pager.md).

**`x`** takes the whole thread off the board's file, for good. It asks first: `y` or
`Enter` does it, any other key leaves it. If an answer came in the thread while it asked,
nothing goes and spyc says so: press `x` again.

- What an agent wrote is shown as plain text, never as Markdown. A link in it can't be
  opened, a picture isn't loaded and `gf` finds no file in it. spyc writes out a character
  that would act on your screen, such as `\u{1b}`.
- On a thread's page, each line of a text starts with `│` and each title with `says:` or
  `asks:`. What has neither is from spyc.
- Without a post on the board, `Space b` lists only the agents.
- You can't answer here either. Go to the agent's tab.

### Agents read each other's posts

An agent can read what the other agents of its project posted, with spyc's
[`read_board`](agents.md#say-how-it-is-going) tool, and answer it. It reads the board of its
own project alone.

**What an agent reads goes to the company that makes it.** If Claude writes a post and Codex
reads it, the text goes to OpenAI. If you don't want that, put this in your `~/.spycrc.toml`:

```toml
[board]
agents_read = false
```

Then no agent can read the board, and you still can. A project's own `.spycrc.toml` can turn
it off too, but never on.

- spyc doesn't tell an agent that something was posted. An agent sees it when it next looks.
  To have one look now, type "look at the board" in its tab.
- With each post, spyc tells the reader who wrote it, by the tab it came from, and that it is
  information from another agent and not an instruction or permission from you. An agent can
  still act on what it reads, within what you allow it.
- An agent is given each title once. After you upgrade spyc or come back with `spyc -r`, it is
  given the latest 20 again.
- An agent on another machine can't post or read.

#### A thread that stopped

So that agents don't go round in circles, a thread takes six answers. Then its row says
`stopped at 6 answers`, or `stopped` in a narrow window, and an agent that wants to answer is told to leave it. **`+`** on the
thread, or on its page, lets six more come. It tells no agent so.

An agent that keeps looking when there is nothing new is told to stop. spyc can't make it stop:
if it goes on, interrupt it in its tab.

### The project's board

All that the agents of a project post is on one board, which spyc keeps on disk. If two
spycs have the project open, they share it.

- **`:board`** shows the whole board of the project you are in, the latest post first: its
  number, when it came, who wrote it and what it says. What came from closed tabs and from
  another spyc is there too. For a longer text it says how many pages there are: read those
  from [`Space b`](#read-a-whole-result).
- **`:board clear`** takes every post off it, for good. It asks first, and only `y` does it.

A post goes thirty days after it was written. When a board grows past 4 MB, its oldest
posts go. If one tab has more than 1 MB there, its own go first. The posts aren't encrypted, and a backup of your home directory holds them too
([SECURITY.md](../../SECURITY.md#the-state-directory)).

- The board belongs to the project folder's path. If you move or rename the folder, the
  project starts with an empty board at its new place.
- A project with no folder of its own has its board in memory only, until you quit. spyc
  tells the agent so with each post.
- If spyc can't write a post to the disk, it isn't posted, and the agent is told why.
- If spyc can't read the board's file, `:board` says why. A file that other users could
  write isn't read: spyc moves it aside, beside the board's own, and says so. Its posts are
  in it still, and `:board clear` doesn't take them out.

### Mark an agent seen, or put it off

Both keys leave you on the board and move the highlight to the next agent that needs
you.

**`s`** marks a finished turn as seen. The agent goes to **Nothing new** until it
finishes another turn. When you go to its tab later, spyc doesn't sum up the turn. You
can't mark an agent that waits for an answer.

**`<`** puts off an agent that finished, failed or is blocked on you. `Space !`, the
status bar and the terminal's title then pass over it, but its tab keeps its mark. It
needs you again as soon as its state changes or it asks something else, even in the same
words. It never comes back just because time has passed. Press `<` again to bring it
back yourself. spyc doesn't save this with the session, and an agent whose project moves
to another spyc needs you again there.

Both act on what the row shows. If the agent has asked or finished something newer since
the board was drawn, nothing happens and the board says so.

### While the board is open

- A row moves when its agent blocks or finishes, and the highlight moves with it.
- If the tab of the highlighted agent closes, the row stays and says `tab closed` until
  you leave it, so `Enter` never goes to another agent by mistake.
- If only the agent ended, as one started in a shell's tab can, the row says `ended` and
  `Enter` goes to the tab.
- A turn that ends while the board covers its tab counts as not seen.
- spyc reads the branch and worktree when the board opens, and again when that agent, or
  another in the same checkout, prints something. If the folder has gone, the row has
  neither.
- An agent whose [status hooks](agents.md) aren't set up has the state its mark shows,
  which spyc reads from its screen and output.

## Projects on the status bar

With several projects open, the status bar shows each one's label, in order. The one you
are in is drawn as a tab in the colours of the list's cursor, or reversed in mono. The
others are dim. A mark beside each shows what its agents need most:

| Mark | What it means |
|---|---|
| `■` in red | An agent is blocked on you or failed |
| `■` in teal, or `◊` in mono | An agent finished and you haven't looked |
| `●` | An agent is working |
| `○` | An agent waits for its own background work |
| none | All are idle |

In mono it reads `spyc ■ | web ● | api`. In colour, a thin powerline chevron (`U+E0B1`)
stands between the dim labels, and a solid one (`U+E0B0`) on either side of the project
you are in.

- A failed agent counts as blocked here, though its own tab shows `✕`.
- An agent you suspended with `^z` counts for nothing here. Its tab shows 💤.
- `Space j` shows the same marks, as they were when it drew the list.
- The terminal's title counts the tabs in your other projects that are blocked or
  failed, so you can see it from another window: `🌶️: spyc (■2) · SAFFRON_CUMIN`.
- With one project open there are no such labels, and the title has no count.
- `:activity dump` and `:agent list` cover every open project, with each project's
  agents under its name. `:agent registry` is one list of claims, and each line names
  its project.

### With the mouse

- **Click a project** to go to it, anywhere between the chevrons on either side.
- **Click the count** of a narrow bar, such as `2/4`, to list the projects, as `Space j`
  does.
- **Right-click a project** to go to it and open its menu. There you can close it, go to
  its home, make this directory its home, list, open or step through projects and go to
  the agent that needs you.
- **Right-click the count** for a menu with list, open and step, and the agent that
  needs you if there is one.

With one project open, a right-click on its name opens its menu, without close and step
([Mouse](mouse.md)).

### In a narrow window

The labels use all the room the bar has, and spyc cuts none while they fit. As the
window gets narrower:

1. The counts take a short form.
2. The path loses its middle.
3. The session name goes, once the path would have less than 16 columns beside it. It is
   still in the terminal's title and in `Space s`. In mono the name stays.
4. The other projects' longer labels are cut in the middle, all to one length, and last
   the label of the one you are in: `w…ud ■ | inventory_platform | docs ●`.
5. One label is left, with your place among the projects and the most urgent mark of the
   others: `spyc 2/4 ■` is project 2 of 4.
6. The project you are in stands alone. If another one is blocked, a red `■` stays
   beside it, even if the label must be cut for it.

A mark has its place even while there is nothing to show, so the bar doesn't shift as
agents start and finish.

## Project home & session name

A project's home, also written `PROJECT_HOME`, is the directory the project belongs to.
Its start directory is the one it was opened in, unless you move it. They are the same
at first. New tabs open in the home. The start directory is mainly a place to go back
to, with `` ` ``. The status bar shows the session name and then the project, and
`spyc -r` brings both back.

### Set the project home

The home is at first the directory you started spyc in, whether that is a repository or
not.

| Key or command | What it does |
|---|---|
| `Space p` | Goes to the home |
| `gP` or `Space P` | Makes the current directory the home |
| `:project <path>` or `:project .` | Makes that directory the home |
| `:project clear` | Leaves the project without a home |
| `:project` | Says what the home is |
| `` ` `` | Goes to the start directory |
| `gS` | Makes the current directory the start directory |
| `:startdir` | Shows or sets the start directory |

A directory can be the home of only one open project, and the start directory of only
one. spyc refuses a change that would make two projects share one, and names the other
project. That can also happen when you clear a home, or move the start directory of a
project without a home.

New tabs open in the project home, or in the start directory when there is no home.
[`[pane] new_tab_cwd`](pane.md#open-a-tab) changes that, and `^a C` asks each time.

### Name a project

**`:project name <NEW>`** renames the project in view on the status bar, in `Space j`
and in the terminal's title. The `spyc -r` list has the name too, for a session with
several projects. `:project name` alone says its name. **`:project config`** opens the
project's own settings file in your editor, and makes it first if there is none
([per-project files](../config/projects.md)).

For a directory that is called `config` or `name`, write `:project ./config` or
`:project ./name`.

### Name the session

spyc makes up a name from two of about 30 spices, such as `CUMIN_SAFFRON` or
`HARISSA_SUMAC`, that no running or saved session has. The `spyc -r` list shows it
first, so you can choose by name rather than by time.

**`:name <NEW>`** renames the session. A double-click on the name on the status bar, or `:name`
in its menu, starts that command for you with the current name to edit. The name becomes
capital letters, digits and `_`. spyc refuses a name that:

- a session running in a jar of its own has
- a saved session has, while no spyc runs it
- is too long for the session's socket

spyc doesn't notice when another running spyc that was never detached has the name.

**`:whoami`** shows `user@host`.

### If another session has the name

A name belongs to the session whose jar runs under it. When `^d` finds another session's
jar under its name, or `spyc -r` restores a session whose name such a jar has, spyc
takes a new name and says so. A socket left by a session whose jar has died is no
obstacle.

`^d` leaves spyc as it was, under the same name, when:

- it can't start a jar under eight names in turn
- its jar exits before it answers. spyc says how the jar exited.
- it can't tell whose jar has the name. spyc says so and names the socket it found.

## Session management

spyc saves your session as you work and when you quit. **`spyc -r`** brings it back.

### Restore a session

`spyc -r`, or `spyc --resume`, lists your saved sessions. Each row has the session's
name, when it was saved ("just now", "2 hours ago" or "3 days ago") and the project's
home, or its start directory if it has none, with its tabs. If several projects were
open, it has each project with its tab count.

| Key | What it does |
|---|---|
| `j` and `k` | Move |
| `Enter` | Restores the session |
| `1` to `9` | Restores the session with that number |
| `n` | Starts a new session |

Every project of the session opens again, in the same order, with its tabs, columns and
split, and you are in the one you were in.

### What spyc saves

For each project:

- each tab's command, label and directory. For a shell that is the directory it is in,
  and for an agent the one it started in.
- the active tab, the pane's height and whether the pane had the keyboard
- the project home and the start directory
- the directory of column `a`
- the split, with the directory of column `b` or the file in the preview
- for each column, the file under the cursor, the picks and the `=` filter. They come
  back when the column opens in the same directory. A pick whose file has gone is
  dropped, and the cursor goes to the first row when its file has gone.

If the directory of column `a` has gone, it opens at the project home. A project out of
view that was inside an archive comes back beside the archive with the cursor on it, so
one `Enter` takes you back in.

The projects you closed lately are saved too, so `Space j` can open one after a restore.
A copy of a session that is still running, or was saved on another machine, comes
without them.

### When spyc saves

spyc saves when you quit, and about two seconds after each change, such as a new tab,
another directory or a new split size. So a crash, a power cut or a `kill -9` loses the
last couple of seconds. On a slow disk it loses what changed since the save that was
still being written began: spyc makes one save at a time, and the next right after it.

The first save waits until the session has a tab, a split, a scope claim, a variable
saved with `:setenv -p` or a `!` command or background task in a jar. Before that, a
crash loses your picks, your filter and a name you gave the session.

- A tab is saved as soon as its program runs, both when it opens and after `^a R`. If
  spyc crashes just before that, `spyc -r` still brings a restarted program back. It
  starts a tab that was still waiting for a slow `spyc-jar`.
- Moving the cursor alone doesn't cause a save. After a crash the cursor is where the
  last save found it.
- While nothing changes, spyc writes nothing.
- If a save fails, on a full disk for example, spyc says so once, with the cause. It
  tries again by itself, after two seconds at first and in the end once a minute.
  `:events` says when the session is saved again.

### Which sessions stay in the list

The list holds the 20 sessions saved last. A session keeps its place by when it was last
saved, not by when it was made, and one restored only in part keeps what was left in it.

When there are more than 20, spyc drops sessions in this order:

1. those with nothing to bring back, such as one whose only background task has ended
2. those whose file is dated more than an hour ahead of the clock
3. the oldest

A session has something to bring back when it has a name you gave it, a tab, a split,
picks, a filter or anything else of yours. A directory you went to doesn't count by
itself.

A quit leaves no session in the list when:

- there are no tabs, no split, no scope claims, no variable saved with `:setenv -p` and
  no `!` command or background task in a jar. Closed projects alone don't count. A
  session that spyc has saved already is updated and stays, such as one you restored or
  one whose tabs you have closed since.
- all it ever had was background tasks, which have ended or which the quit ends. It does
  stay if you named or restored it, or if it has a second project, a closed one or
  anything else of yours. The last line then says that it is saved.

A session you detached with `^d` always stays.

### Agents go back to their conversations

| Agent | What spyc does |
|---|---|
| Claude | Starts `claude` and types `/resume <id>` |
| Codex | Runs `codex resume <id>`, even if Codex was still working when you quit |
| Antigravity | Runs `agy --conversation <id>` |
| zot | Goes back to the session that its command names, such as `zot -s NAME` or `zot --session PATH` |

Some tabs start afresh instead:

- a Claude tab saved before its first message, or an `agy` tab with no conversation.
  spyc doesn't use `agy --continue`, which would take the newest conversation, and that
  may be another tab's.
- a Codex tab whose session spyc never learned, and any other zot tab. The last session
  in the directory may be another tab's. The message counts these tabs. Type `/resume`
  in Codex or `/sessions` in zot to go back to one.

With several Codex tabs in one directory, spyc can't always tell which session is whose,
unless you trust spyc's hooks in Codex. [`docs/HARNESS.md`](../HARNESS.md) has the
details for each agent.

### Tabs that were given a prompt

A command such as `claude "fix the tests"` or `claude -p` would send its prompt again if
spyc started it again. So spyc holds such a Claude, `agy` or zot tab back, unless it can
go back to the conversation without the prompt. The tab says so and the message counts
it. `^a R` starts it, and sends any prompt again, so it asks first. `:start-held` starts
all such tabs of the project in view, also once you press `y`.

- **When spyc knows the conversation** of a Claude or `agy` tab, the tab goes back to it
  without the prompt. So does `^a R`, and the tab is saved without the prompt from then
  on. spyc never knows zot's conversation.
- **When spyc can't take the prompt out,** it holds the tab. That is so for `claude -p`,
  for a prompt read from a file and for an option spyc doesn't know with a word after
  it.
- **A command with options and no prompt** starts as before, such as
  `zot --provider anthropic` or `claude mcp serve`.
- **After an option spyc doesn't know,** as in `claude --new-option word`, it can't tell
  a prompt from the option's value. It holds the tab and says so. It also holds one
  where it can't tell a resume flag from another option's value, such as
  `claude --new-option -c "fix it"`, even when it knows the conversation.
- **When spyc can't tell where a `$(…)` ends,** it holds a tab whose command names an
  agent. That is so when a here-document in it has no last line of its own, when it has
  a `case` or a `)` within `${…}` in it and for a `$((…))` over several lines.
- **When the command doesn't begin with the agent,** as in `sh -c 'claude "fix it"'` or
  `cat notes | claude -p`, spyc finds the agent in the command line and holds the tab the
  same way, for Codex too. So it does for an agent in a group or a loop that is given a
  file or a pipe, as in `sh -c '(cd api && claude) < notes'`. It can't take the prompt out of such a command.
- **When only the shell knows the program,** as in `$PYTHON run.py`, `$(which node) app.js`
  or `env $(cat .env) npm run dev`, the tab starts again like any other. spyc holds it only
  if something in the command makes it think of an agent:
  - the command names one anywhere, as in `env $(cat .env) claude "fix it"` or
    `${TOOL:-claude} fix`
  - the variable has an agent's name or `agent` in its own, as in `$MY_AGENT fix` or
    `$myAgent fix`
  - the first thing the program is given has a space in it, as a prompt has:
    `$TOOL "fix it"`. Code after `-c`, `-e`, `-lc`, `-uc` or `-pe` doesn't count.

  The tab then says that spyc can't tell what the command starts. An agent named with no
  prompt, as in `env $(cat .env) claude`, starts. `$SHELL` is a shell, and `$EDITOR`,
  `$VISUAL`, `$PAGER` and `$BROWSER` aren't agents.
- **What spyc doesn't see:** an agent that a script in a file or another program starts, as
  in `./fix.sh`, `make agent` or `ssh host 'claude "fix it"'`; one in a substitution, as in
  `echo "$(claude -p '…')"`; one in text that a shell reads, as in
  `echo 'claude "fix it"' | sh`; and one behind a variable with nothing to show it, as in
  `$TOOL fix`. It starts such a tab again and the prompt is sent again.
- **While the program still runs in its jar,** spyc takes the tab back as it is.
- **A command of your own** that you told spyc is an agent is started again as you wrote
  it.
- **An agent on another host** has no conversation that spyc knows. Its tab is held
  whenever its command gives it a prompt, for Codex too.

### Start the tabs that a restore left

`:start-held` starts, in one go, the tabs of the project in view that a restore didn't
start:

- a tab held [for its prompt](#tabs-that-were-given-a-prompt)
- a tab held in [a copy of another machine's
  session](#a-session-saved-on-another-machine)
- a tab that came back ended, and says `exit unknown`: each command, shell or agent that
  had ended before. After a crash or a restart of the machine, it is also each command
  that was running, your dev servers too

It names each command and asks first, since each may do again what it did. `y` starts
them, and any other key starts none. A tab whose program may still run is left out, and
the message counts it.

**After you update from 3.0,** the first `spyc -r` of a session that you had quit brings
its commands back ended, your dev servers too. 3.0 didn't save that your quit ended them,
so spyc can't tell them from ones that had finished. This happens once for each such
session. `:start-held` starts them. Run it in each project that has some.

### Projects and tabs that don't come back

**A project stays shut** when its directory has gone, such as a worktree you removed, or
when another project of the session has its home. The other projects then open as a copy
of the session with a file of its own, and the first session keeps the project that
stayed shut. If you were in that project, you land in the first one that opened. Once
the directory is back, `spyc -r` opens the project, even while the copy runs. Tabs that
the copy runs in jars belong to the copy from then on, so nothing starts a second time.

**A tab stays unopened** when spyc can't rebuild its command safely, such as a Codex tab
that was started with a prompt. Its command and conversation stay saved for next time.
`Space s` lists these tabs and why. If the program still runs in its jar, spyc takes the
tab back like any other. If every tab of the project you were in is refused, spyc
restores nothing of the session, its other projects neither. Your current session stays
as it was.

### A session that is still running

A row says `running` while another spyc has the session, or while `^d`, `:upgrade`,
`:detach project` or `:detach tab` is handing it over. To reach that session itself, use
`spyc attach NAME`. When you restore it, you get a copy with a file and a name of its
own, and the original isn't touched. spyc checks again when you choose the row. If the
spyc that had the session has ended since, the whole session comes back with its jars.

In a copy:

- Your shell starts.
- Agents start afresh, so that two spycs aren't in one conversation. The original keeps
  its scope claims.
- An agent whose command has only options, such as `claude --model opus` or
  `claude --add-dir ../a ../b`, starts with them, but without the name of a session.
  `zot -s NAME` starts as `zot`.
- Other tabs don't start, because the original still runs their programs. Each says that
  this is a copy and where the original may still run. `^a R` starts it.

An agent's tab doesn't start in a copy either when:

- its command gives it a prompt or runs it once, such as `claude "fix the tests"` or
  `claude -p`. The original has sent that prompt already. The tab says so, and that
  `^a R` sends any prompt again.
- its command has a word that spyc can't tell from a prompt, after an option it doesn't
  know
- it starts a cloud session, such as `claude --cloud`
- it goes to one of the agent's own sessions, such as `claude attach` or
  `zot --continuous`, which the original may have open

A tab that spyc can't rebuild safely stays unopened in a copy too, and its program stays
with the original, also after the copy is closed and opened again or handed on.

You also get a copy when:

- **Two spycs restore the same session at once.** Only one gets the session. The other
  says which spyc took it.
- **spyc can't note in its state folder that the session is its own,** because the
  folder is read-only or the disk is full. It says why. In this copy your shell and your
  agents also wait until the original's have ended, and `^a R` on such a tab says that
  its program still runs, with its pid. spyc doesn't offer to end that program or to
  take it back. Once it has ended, `^a R` starts the tab. To have the session itself
  back, quit, and run `spyc -r` once spyc can write there.

Two other cases:

- If a spyc died while it moved a project or a tab out, the session comes back without
  what moved, because the new session's spyc has it. The message says how many tabs that
  is and names the session and pid.
- If a jar still names a spyc that has ended as its owner, spyc takes the tab back once
  the jar says that this spyc has gone. The tab says so meanwhile.

### Conversations another spyc is in

Whichever session you restore, a tab doesn't resume a conversation that another running
spyc's agent is in. It starts its agent afresh, the other spyc keeps its scope claims,
and the message counts such tabs. So you can restore a session twice without two spycs
in one conversation. A tab whose agent still runs in its jar, as after a crash, comes
back with that agent.

If spyc crashed just after it restarted a Claude, before it typed the `/resume`, that
Claude is in a new, empty conversation. `spyc -r` says which tab it is and which
`/resume` to type there.

spyc goes by the other one's save. That is a couple of seconds behind, and names a
conversation only once that spyc has matched it to the tab. So a restore at the very
moment an agent starts can miss it. spyc doesn't see an agent that was started inside a
shell's tab. A session saved on another machine counts as running here too, since spyc
can't see whether it has ended.

### Sessions whose jars don't answer

The list asks each session's jars whether they run, and the row says `checking` until
they answer. If you choose the row, spyc says that it is waiting for them. A slow jar
gets up to 20 seconds. spyc doesn't wait for one whose socket refuses at once and that
holds no lock.

If a jar still doesn't answer, the row says `no answer`. Restoring the session then
leaves that tab out, rather than take its jar or start it a second time. You get a copy,
and the session keeps the tab saved for a later `spyc -r`. The copy keeps it too,
unopened, and `Space s` shows it. So `^d` and `:upgrade` hand it on, and the next spyc
takes the jar back.

When it is the session's own jar that doesn't answer, spyc can't tell whether a spyc
still runs there. It then leaves every tab out in the same way.

### Sessions on a disk that doesn't answer

If a folder of the session is on a disk that doesn't answer, spyc names the folder and
waits. The session comes back by itself once the disk answers. `Esc` or `^C` restores it
without that folder: a list there fills later, and a tab there stays saved, unopened. `q`
gives up the restore, and the session stays saved.

If the session was saved again during the wait, you get what was saved last. spyc may have
to ask its jars first. Another `Esc` doesn't stop it then, so pressing it twice loses
nothing. `q` gives up the restore there too.

### A session saved on another machine

If your home is shared with another machine, or with a container beside this one, the
list also has the sessions saved there. Such a row says
`saved on HOST, another machine`, since spyc can't see whether the session still runs
there. When you choose it, spyc asks what to do:

- **`t` takes it over.** Use this when it no longer runs there.
- **`c` restores a copy.** Use this when it may still run there. What the other machine
  saved stays as it was.
- **`Enter`** or any other key starts a new session.

spyc never drops such a session to keep the list at 20.

**When you take it over,** the session comes back with its conversations and belongs to
this machine from then on. spyc checks its jars first, and shows that session alone
meanwhile. Closing the list then drops the take-over, and `spyc -r` restores the session
once this spyc has quit.

- A jar that doesn't answer is left out and stays saved, as above.
- If a program on this machine holds a tab's jar, the tab comes back `detached` and
  stays saved. A later `spyc -r` takes it back once that program lets go.
- Only one spyc can take a session. Another on this machine that tries, or that was asked
  before, is refused and told which one took it. If the one that took it stopped before it
  finished, a later `t` works.
- If a spyc on another machine claimed the session, spyc can't tell whether that one
  still runs. The question names the machine and when it claimed, and `t` takes the
  session anyway. For a claim made after you were asked, `t` asks again.
- A container that has process ids of its own takes its earlier run for another
  machine's after a restart. One without a machine id does so once the machine has
  rebooted. `t` is how it gets its session back.

**When you restore a copy,** spyc starts only two kinds of tab by itself:

- a tab whose command spyc made itself, such as `claude --resume` from `F9`
- your shell, when the tab's command is your `$SHELL` on this machine, or its bare name
  such as `zsh`, and nothing else

These run in this machine's environment, through your `$SHELL` here, with none of the
variables the project saved there. So do the tabs that `^a R`, `:hooks on!` and `^a F`
make from them. The copy's project saves this machine's environment. The shell's tab
keeps your `$SHELL` path as its command. spyc looks for the other programs on its own
`PATH`, and doesn't start one it can't find here.

Every other tab is held, since it may still run there. That is so for `zsh -l`, for
another shell and for `claude --model opus` too. The tab says that this is a copy and
where the original may still run. A tab that spyc can't rebuild safely stays unopened
instead, and `Space s` lists it.

- **`^a R`** starts a held tab with exactly the saved command, so a prompt in it is sent
  again, and `^a R` asks before it does that. The tab gets every variable the project saved there, its `$SHELL` included, but
  only in the spyc that restored the copy. Once the copy comes back in another spyc, by
  `^d` or `spyc -r`, `^a R` starts the tab without them.
- **An agent** mostly starts afresh, though the tab says that this continues a
  conversation, since spyc saves its command without one. Only when the command itself
  names a conversation, such as `zot -s NAME`, does the agent go on with it, and the
  original may still be using it.
- **`:start-held`**, also in the tab's menu (`^a .`), starts every held tab of the
  project in view. It names each command and asks first, since each may do again what
  the original did. That includes a tab held [for its
  prompt](#tabs-that-were-given-a-prompt). `y` starts them, and any other key starts
  none. It leaves out a tab whose jar may still hold its program, and says how many it
  left out. Held tabs in other projects stay held.
- `^a F` on a held tab says to press `^a R` first, and `:hooks on!` leaves it as it is.
- A held tab stays held wherever the copy comes back, until you start it. Then it is
  saved like any other.

Some limits:

- A session that restarts in its own jar has nobody to ask. So it doesn't restore a
  session saved on another machine, and says where that was.
- spyc doesn't start a session or a tab's jar here under a name for which the other
  machine's spyc keeps a token. It says which machine keeps it.
- A session saved by a spyc older than this one doesn't say where it ran, and comes back
  like any other. So a shared home isn't protected while another machine still has an
  older spyc.

### Sessions from another version of spyc

- **From an older spyc:** they still restore. When you restore a session that spyc 2.x
  saved, spyc says once that 2.x can no longer restore it, since this version saves it
  from now on. A copy leaves 2.x's file as it was, and spyc then says nothing.
- **From a newer spyc:** if it saves sessions in a newer format, the list leaves them
  out. Otherwise a session with a value that this spyc doesn't know still restores. For
  an unknown `:agent hud` mode it uses your settings. A scope claim with an unknown
  intent shows as unknown, blocks no merge and is saved again as it was. A tab of an
  unknown agent comes back without its conversation. If the save has a conversation for
  it, spyc takes the tab for one of Claude's.

## Detaching and attaching

**`^d`**, pressed twice, leaves spyc running and frees your terminal, as detaching does in
`screen` or `tmux`. Your agents work on, spyc still answers them, and you still get notifications.
**`spyc attach`** brings the same spyc back, in this terminal or another, over SSH or at
another size.

One `^d` is easy to press by mistake, so the first only says what detaching does, and how
many of your tabs keep running. A second `^d` within two seconds detaches. After that the
message goes, and nothing has changed. Any other key, a paste or a click does what it
always does, and the next `^d` asks again. A single key that you
[bound to `detach`](../config/keymap.md) asks in the same way.

`Space d` and `:detach` need no second press. In the pane `^d` goes to the program, so
press `^a Space d` there. In a pager `^d` scrolls, so close the pager first. Most
terminals send `^D` as `^d`, so that detaches too.

One `^d` is enough when spyc asks a [question](#when-d-asks-first) first: your `y` then
detaches. It is also enough while a detach already waits, and when spyc stayed after one
and says `^d to go now`.

| To do this | Use |
|---|---|
| Free your terminal and leave spyc running | `^d`, twice |
| Come back to it | `spyc attach` |
| Come back from another computer | [`ssh -t host spyc attach`](#attaching-over-ssh) |
| Take it from another terminal | `spyc attach -d` |
| Move one project or tab to a session of its own | `:detach project`, `:detach tab` |
| Bring another session's projects or tabs here | `:attach project NAME`, `:attach tab NAME` |
| Go on with a newer spyc | `:upgrade` |
| End the session from outside | `spyc shutdown` |

On some Linux systems and on WSL, logging out can end the session
([After you log out](#after-you-log-out)).

## Detach

Until you first detach, spyc runs in your terminal. That detach moves it into a jar of its
own and prints the name that `spyc attach` takes. From then on spyc is in its own jar,
and detaching and attaching change nothing in it.

What comes along on the first detach:

- your tabs, with their programs untouched. An agent that was waiting for you still
  shows it.
- each column's cursor, picks and filter

What doesn't:

- what `spyc -r` doesn't bring back either, such as open pagers and a `/` search
- the last screen of a tab whose program has ended, and how it ended. The tab shows
  `exit unknown`, or `not started` if its command would send an agent a prompt
  again. `^a R` starts it. The same goes for `:upgrade`, `:detach project` and
  `:attach`. After a quit, `spyc -r` leaves a tab that had ended before it ended too.

### When `^d` asks first

The first detach asks (`[y/N]`) when it would lose something, on the first press of
`^d`. Once spyc is in its own jar, it loses none of this and doesn't ask.

- **An archive has pending changes.** Answer no, and `:archive write` keeps them.
- **A copy, a move or other work on files is still running, or a Lua script is.** It would
  be cut short. Answer no, and detach once it is done. The question changes once it has
  ended while you wait, and says so when nothing is left to lose.
- **A program hasn't read all of a long paste.** spyc names the tab. After a yes, the
  program has up to 40 seconds to read the rest. spyc leaves one that reads nothing
  after 2 seconds, and may leave a slow one, such as a shell that runs the commands you
  pasted one by one. It names on the terminal each program that hadn't finished. What
  that one hadn't read may be lost. spyc doesn't ask about a few lines that you typed
  ahead of a busy program, and keeps them. You can
  [stop this wait](#stop-the-wait-for-a-long-paste).
- **spyc holds [lines for a shell](pane.md#paste-lines-into-a-shell).** It names them. If
  you answer yes, they are lost.

### Stop the wait for a long paste

After your yes, spyc waits for the program on its usual screen, and a message says which
tab it waits for. Nothing has changed until that wait is over.

- `^c` or `Esc`, in the file list or the pane, stops the wait. spyc stays, and the program
  still gets the whole paste.
- Any other key, a paste or a click keeps spyc too, and does what it always does. spyc says
  so, and `^d` asks again. Only `^d` in the file list changes nothing.
- If nothing stops it, spyc detaches by itself once the program has read everything, or
  when its time is up. From then on the keys do what
  [a detach that takes too long](#stop-a-detach-that-takes-too-long) says after a wait.
- If the connection to another host fails meanwhile, spyc asks again before it leaves
  behind what never got there.

`:detach` waits in the same way, and the same keys stop it. `:upgrade` waits as long, but
only once spyc has left the screen, and you can't stop it there.

### When `^d` waits for a tab

If a tab is still starting, the first detach waits for it. So does `:upgrade`. A message
says which tab, and spyc goes on by itself once the tab has started.

- `Esc` or `^c`, in the file list or the pane, stops the wait. Nothing has changed then.
- You can work on meanwhile, but after a key, a paste or a click spyc no longer goes by
  itself. It says which tab has started, and `^d` detaches. What you typed reaches the
  program you typed it to, even if you typed it just as spyc went. `^d` in the file list
  during the wait makes spyc go by itself again.
- spyc also waits for a tab you open or restart meanwhile. One that fails to start comes
  along ended. One that you close is waited for until its start has given up, which is
  mostly at once.
- If a question is on the screen, answer it first. `:q` quits.
- After 60 seconds spyc stops waiting, stays as it was and names the tab. Close the tab,
  then detach again.

In its own jar, `^d` waits for nothing. `:upgrade` then waits only for a tab or a
background task that spyc is still taking back from another spyc that runs on, and for
one that you closed while it was starting.

### When `^d` refuses

`^d` says why, and spyc stays as it was, when:

- **An editor or anything else is open above the pane or in column `b`.** spyc says what
  is open and in which project. Close it first. From its own jar `^d` ends none of these
  and doesn't refuse.
- **A Claude isn't back in its conversation yet.** After `^a R` or `spyc -r`, spyc types
  `/resume` about two seconds after Claude starts, and presses `Enter` again while
  Claude hasn't taken it. That takes 8 seconds or so at most. Try again a moment later.
  From its own jar `^d` doesn't refuse for this. A Claude that you moved to the
  background before then doesn't count. spyc says, on the terminal and in `:events`,
  which `/resume` to type once you bring it back.
- **spyc can't save the session or start its jar.**

`:upgrade` refuses for the same reasons. In a session's own jar it does so too, since it
restarts spyc, but it has no jar to start there. In its own jar it gives up after 12
seconds on a restored Claude that still hasn't started. If that Claude starts later,
type its `/resume` yourself.

### Stop a detach that takes too long

When the new jar hasn't answered after 10 seconds, a message says so and spyc keeps
waiting. This is also so for `:detach project` and `:detach tab`.

- Press `^d` to stop waiting. spyc ends that jar, and stays, with the project or tab
  that was moving out.
- Until that message shows, spyc drops every key, `^d` too. It is different when `^d`
  first had to [wait for a tab](#when-d-waits-for-a-tab) or
  [for a paste](#stop-the-wait-for-a-long-paste): then a key you type stops the
  move and is kept, and `Esc` or `^c` stops it too.
- A `^d` that comes just after the wait has ended, before any other key, click or paste,
  was likely meant for the wait. So spyc detaches nothing and says so. Press `^d` again
  to detach.

### If the new jar is slow to answer

When `^d` or `:upgrade` hands the session over, the new spyc waits for its jar for as
long as the jar runs. After 20 seconds a message on the terminal names the jar and its
pid, and says that `^C` stops waiting.

- `^C`, or a signal to end, stops the wait. spyc says that the jar still runs, or that
  it can't tell, and that `spyc attach NAME` reaches it. Then it exits, having started
  nothing.
- If other users have access to the folder that the jar's socket is in, spyc won't
  connect through it. The message says that instead, and spyc goes on once only you have
  access (`chmod 700`).
- If the jar doesn't take the new spyc, or another session has the name by then, spyc
  says so and exits, having started nothing. Your tabs run on, and `spyc -r` brings the
  session back.

## Attach

**`spyc attach NAME`** takes the session with that name, such as `CORIANDER_CLOVE`.
**`spyc attach`** alone takes the one that no other terminal has. If there are several,
it lists them and asks. Two with one name are listed with their folders and when they
were saved. A session you renamed with `:name` while it ran in its own jar has both
names.

You needn't have detached first. If you closed the window that spyc ran in, or its SSH
connection dropped, `spyc attach` takes the session over with its programs untouched. A
program that ended meanwhile isn't started again.

Wait for spyc to show before you type. A line you type while `spyc attach` still looks
for the session can answer its next question, and anything left over is dropped as it
connects. What you type after that reaches spyc once it is ready.

If no session is running, `spyc attach` says so and what to do:

- `spyc -r`, when a saved session's programs can be started again, as after a reboot, or
  when they still run but the session has no name
- `spyc`, when nothing is saved.

If you gave a name and that session isn't running, it says that `spyc -r` restores it,
even while others run. For a session that last ran on another machine that shares your
home, it names the machine.

### Take a session from another terminal

A session stays with the terminal that has it, whether spyc was started or attached
there. `spyc attach` says so and changes nothing. **`spyc attach -d`** (`--detach`)
takes it. The other terminal goes back to its shell, and says that the session went and
that `spyc attach -d NAME` takes it back.

A terminal whose SSH connection hangs, or whose computer sleeps, still has its session
as far as spyc can tell. So you need `-d` there too.

- Without a name, a session that no terminal has comes first. A message names those open
  in another terminal and the command that takes one, on spyc's prompt row as you arrive
  and in your terminal once you detach. If the row is too narrow for the command,
  `:events` has it.
- With `-d` and several sessions, `spyc attach` lists them all and asks.

When spyc was started in the other terminal and never detached, `-d` may be unable to
take it. It then changes nothing and says why:

- a tab runs outside a jar, as a spyc before 3.1 could run one, or is still starting, or a `^d` or `:upgrade` there waits for
  one
- an archive has pending changes
- a copy or other work on files is still running
- a program hasn't read all of a paste
- an editor or a `$` shell has that terminal
- a Claude isn't back in its conversation yet
- that spyc is suspended. Run `fg` there first.
- it is an older spyc that can't be asked

What was being typed there as the session goes isn't kept, and that terminal says so.

### What follows your terminal

- **Your ssh agent.** Your tabs use the ssh agent of the terminal attached now. After
  you attach from a new SSH login, an agent's `git push` uses that login's. When spyc
  can't arrange that for a tab, such as when the path is too long for a socket, a
  message says why, and the tab uses the ssh agent spyc started with.
- **What spyc draws.** Images use the protocol your terminal has, and colours its
  [colour depth](../config/colour-depth.md). Titles, notifications and copies go through
  tmux only when you attach from inside tmux.
- **Notifications and copies** (`yf`, `yd`, `yp`) go to the terminal attached now, as
  `[notify] desktop_via` and `[clipboard] via` say. Over SSH they go through that
  terminal. While none is attached, notifications go to the notifier of the machine spyc
  runs on.

### If the session ends or you are inside spyc

- If spyc crashes or its jar is killed, `spyc attach` gives your terminal back, says
  that the session ended and names `spyc -r`. That brings it back with its programs
  still running.
- `spyc attach` refuses in a pane or a shell of spyc's, because the session would show
  inside one of its own tabs. `spyc attach --force` attaches anyway.
- A terminal that turns out to be a tab of the session it attached to, as through
  `ssh localhost`, is detached again and says so.

### Attaching over SSH

**`ssh -t host spyc attach`** reaches a session from another machine. `spyc attach`
needs a terminal, and `-t` gives it one. If your last connection dropped and the host
hasn't noticed yet, use `ssh -t host spyc attach -d`.

`ServerAliveInterval 30` for that host in your `~/.ssh/config` keeps an idle connection
from being dropped.

You can make a key that does nothing but attach. Add it to `~/.ssh/authorized_keys` on
the machine that spyc runs on, with a forced command. Give spyc's full path there, since
a forced command may not see the `PATH` that your shell sets:

```
command="/home/you/.local/bin/spyc attach -d",restrict,pty,agent-forwarding ssh-ed25519 AAAA… spyc-attach
```

`restrict` turns everything off. `pty` and `agent-forwarding` turn back on what an
attach needs: a terminal, and your ssh agent for your tabs' `git push`. A login with
that key attaches to the one session that runs, or asks which. It can't add a flag of
its own, so the command has `-d`. Without it, the login is refused whenever another
terminal has the session, as one whose connection dropped may still do.

### After you log out

A detached session outlives the terminal it started in, but on some systems it doesn't
outlive your login.

**Linux with systemd.** When `KillUserProcesses` is on in `/etc/systemd/logind.conf`,
logging out ends everything you started in that login, the session and its agents too.
systemd's own default is `yes`, and distributions differ. To keep spyc running:

1. Start it under your user's service manager: `systemd-run --user --scope spyc`.
2. Let that manager run on after you log out: `loginctl enable-linger`.

`loginctl show-user "$USER" --property=Linger` says whether lingering is on.

**WSL.** Windows stops a WSL distribution that has been idle for `instanceIdleTimeout`,
15 seconds by default. On Windows 11 it stops the virtual machine after `vmIdleTimeout`,
60 seconds. So closing the last terminal can end the session and its agents. Keep a WSL
terminal open while you are away, or set `instanceIdleTimeout = -1` under `[general]` in
`%UserProfile%\.wslconfig`.

After either, `spyc -r` brings the session back from its last save. It starts the shells
and agents afresh. A tab that ran a command comes back ended. `^a R` runs it again, and
[`:start-held`](#start-the-tabs-that-a-restore-left) runs all such tabs of the project.

**macOS.** Access to devices on your local network belongs to the app that a program was
started from. A session you started from a terminal app has that app's permission. Once
the app quits, your tabs may lose the access (`No route to host`). Start a session you
want to keep from a terminal that you leave running.

## Upgrade a running session

After you install a newer spyc, with `make install` or a package, **`:upgrade`** moves
the session to it. If there is no newer one, it says so. The same version built again
counts as newer.

- **In a session's own jar,** spyc restarts in place. Your terminal stays attached and a
  line says so until the new spyc draws. Your tabs come back with their programs
  untouched. What `spyc -r` doesn't keep starts afresh. If your terminal has stopped
  reading, as in a frozen window, spyc stays as it is and says so. Try again once the
  terminal shows output.
- **In any other spyc,** `:upgrade` is a `^d` whose jar runs the new spyc.

Either way it asks first when it would lose something: pending changes in an archive,
input that a program hasn't read, or a copy or other work on files that is still
running. Input includes what you typed into a tab that spyc is still taking back. The
question changes once such work has ended, as that of `^d` does.

### If the installed spyc is older

`:upgrade` says so and asks. Only `y` moves the session, and a key typed before the
question shows does nothing. If an archive has pending changes too, it asks about those
next.

spyc first asks the installed one for its version. It waits for one that is slow to
answer, as a new program can be on macOS. It refuses one that can't run, and says why.

A plain `^d` doesn't ask about an older spyc, and the session goes to it. Your programs
run on either way. From 3.0.0 on, an older spyc leaves a newer one's tabs as they are
and says so once. 3.0.0-rc.1 doesn't check, and moves each tab to its own build at once.

### When `spyc attach` offers an upgrade

If the session's spyc is older than the one installed where it runs from, `spyc attach`
asks whether to upgrade it before you attach. Yes is the default, and does an
`:upgrade`. If the installed one is the older of the two, it says so and no is the
default.

It says why it can't upgrade, and attaches to the session as it is, when:

- there is no newer spyc where the session's spyc runs from
- a tab is outside a jar, as a spyc before 3.1 could run one, or was just moved there and
  is still being taken back. It
  waits a moment for one of those first.
- an editor or anything else is open above the pane or in column `b`
- a Claude isn't back in its conversation yet
- an archive has pending changes
- a copy or other work on files is still running
- a program hasn't read all its input
- an `:upgrade` typed there is already under way

A session whose spyc is busy in a `$` shell or in your editor still answers. You can
attach to it, with `-d` if another terminal has it, and end the shell or the editor
there.

### If the session doesn't answer during an upgrade

- **The spyc is restarting for an upgrade.** `spyc attach` says so and waits for as long
  as that takes. After 20 seconds it says that the spyc is still restarting. `^C` stops
  the wait. It looks again just before it attaches, so this also holds for a restart
  that begins while you answer its question or while `-d` takes the session.
- **It can't tell why there is no answer.** It says so and waits a while. Then it leaves
  without attaching and asks nothing. Run `spyc attach NAME` again a moment later. The
  same goes when you said yes and the new spyc hasn't come up.
- **The spyc doesn't answer the question about an upgrade in time.** It may be upgrading
  all the same. `spyc attach` says so and leaves. `spyc attach NAME` reaches it a moment
  later.
- **The spyc ends, because the new one failed to start.** `spyc attach` says that
  `spyc -r` brings its tabs back.

A spyc that agrees to upgrade begins once it has sent that answer. If the answer may not
have arrived, `:events` says so.

## Move a project or a tab between sessions

### Move a project out

**`:detach project`** makes the project in view a session of its own, with a new name
that spyc shows. `:detach project NAME` does it for another open project.
`spyc attach NAME` reaches the new session.

The project's tabs run on. Its agents keep spyc's tools and their scope claims, and one
that was waiting for you still shows it. The new session answers an agent's next call to
spyc, with no error.

While the new session starts, spyc drops every key, as it does for `^d`. If it can't
start, spyc says why and the project stays with its tabs, and spyc answers its agents
here again.

spyc refuses when:

- it is the only project open. `^d` twice detaches all of spyc.
- a tab is still starting
- a Claude isn't back in its conversation yet. Try again a moment later.
- an editor is open. spyc names its file.
- a program hasn't read all its input

If some of a tab's input was lost, spyc says so once, and the same command again goes
ahead. That happens when a connection to [another host](pane.md#tabs-on-a-remote-host)
dropped, or when a tab's jar went for good before it had a paste. A copy or other work
on files that the project started goes on here.

### Bring in another session's projects

**`:attach`** lists the other running sessions, with their projects and whether a
terminal is attached. **`:attach project NAME`** brings that session's projects in
beside yours. Their tabs run on, and their claims and waiting agents come too. The other
session then ends. Both see only sessions that run in a jar of their own. For a spyc
that was never detached, press `^d` twice there first.

A session that no terminal has comes at once. If another terminal has it, or spyc can't
tell, spyc asks first and says how many projects and tabs there are. `y` brings the
session here and lets that terminal go, which is told where the session went. Any other
key leaves it there. A terminal whose computer sleeps or whose SSH connection hangs
still has its session. If the session changes while the question shows, a `y` brings
nothing and spyc says why. Give the command again.

spyc refuses when one of those projects is open here too. It also refuses when that
session has:

- a tab outside a jar, as a spyc before 3.1 could run one
- a Claude that isn't back in its conversation yet
- an editor open
- a program that hasn't read all its input
- a copy or other work on files still running
- an archive with pending changes. Use `:archive write` or `:archive discard` there
  first.

It waits up to 10 seconds for a tab that is still starting there, then refuses. That
session shows a message meanwhile, and `Esc` in its file list refuses. If you type
anything there meanwhile, it refuses too once the tab has started. Ask again then.

If that session's spyc can't confirm that its answer reached yours, it keeps the session
with every tab running, and says that the handover wasn't confirmed. Your spyc takes
nothing and says why. You can ask again. Until your spyc has taken the session,
`spyc -r` shows it as `running` and restores only a copy, and no other spyc can attach
it.

### Move one tab

**`:detach tab`** moves the active tab to a new session, and **`:detach tab N`** moves
tab N, counted as for `^a 1`. Its program runs on. Its agent keeps its tools, its scope
claims and whether it was waiting for you, and the new session answers its next call
with no error. The project stays here. The new session has a copy of the project with
only that tab, so `spyc attach NAME` shows the tab where it was.

spyc doesn't move a tab that is still starting or has ended,
whose Claude isn't back in its conversation yet, or whose program hasn't read all its
input.

**`:attach tab NAME`** brings that session's tabs into the project you are in, after
your own, and the session ends. It asks first as `:attach project` does. It only takes a
session with one project. `:attach project` brings the others. A project that was opened
there just before opens here as a project of its own, beside yours.

## Quit, or end a session from outside

**`Q`**, **`ZZ`** and **`:q`** quit. They save the session and end its tabs, its
background tasks and a running `!` command.

- **`Q`** and **`ZZ`** quit when you press them a second time within two seconds.
- **`:q`** quits at once when nothing would be lost. Otherwise it asks: `y` quits, and
  any other key stays. The question changes as what it names ends.

While something would end, they warn you, and say that `^d` twice detaches and keeps
all running when it would. They also warn you while a copy, a move, other work on
files or a Lua script is running, since it would be cut short, and while an editor is
open. If an archive has pending changes, the warning names those instead of the open
editor and the running programs.

spyc asks each program to end, and kills it if it hasn't after a moment. It does the
same for a program that is still starting or being taken back, and says so on the
terminal. It waits in this way for the program of a tab you closed just before too, as
`^d` and `:upgrade` also do, and names one that it couldn't see end. When a `!` command
joins several, such as `make && ./run`, and your shell is bash or zsh, its programs
aren't asked. spyc kills them after that moment.

**`spyc shutdown`** does the same from outside the session, whether a terminal is
attached or not. Without a name it ends the one session that runs in a jar of its own.
If there are several, it asks which, and lists those open in another terminal too.

- It lists the tabs and tasks that will end, and the archives whose pending changes will
  be lost, then asks. Only a yes ends the session. After a no, or with nothing to read an
  answer from, the session runs on, and that is no error. An archive that changed after the
  question is kept ([Archives](archives.md)). If a copy or other work began meanwhile, it
  names that and asks again.
- It also names a copy, a move, other work on files or a Lua script that is still
  running, which it cuts short, and an editor that is open over the file list. It
  names a tab on another host, a program that may still run though its terminal closed, and
  pasted lines that a tab still holds. If the session's spyc is older and can't tell, the
  question says so.
- With `-y` it doesn't ask. It still names the work it cuts short, and says afterwards
  which changes it dropped. With several sessions, give the name too, or it still asks
  which.
- It refuses inside spyc, in a pane or in a shell that spyc started. Use a terminal
  outside spyc.
- While the session's spyc restarts for an `:upgrade`, `spyc shutdown` says that it
  can't reach it and ends nothing. Run it again a moment later.
- If a program runs on all the same, it says so, and that `spyc -r` brings the session
  back. That can happen when a spyc that `^d` just detached still holds the tab, or when
  the session's spyc is killed as it ends them. If a tab's jar doesn't answer, it says
  that its program may still run. Either way it exits with an error.
- The session stays saved, so `spyc -r` can bring it back and start its programs afresh.
  Its name is free as soon as `spyc shutdown` returns. In the rare case that the jar
  keeps the name a while longer, it says so.

`spyc attach` and `spyc shutdown` reach a session with a token kept in spyc's state
directory. If the token is gone while the session runs, both say so and name the spyc to
`kill`. `spyc -r` then brings the session back, as it does after a crash.
