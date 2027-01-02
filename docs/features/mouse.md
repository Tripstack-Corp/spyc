# Mouse

Part of spyc's [feature reference](../../FEATURES.md). What the mouse does in spyc. Its settings, and what text selection costs in each terminal, are on the [mouse configuration page](../config/mouse.md).

The mouse works everywhere in spyc, whichever part has the keyboard:

- The **wheel** scrolls what is under the pointer.
- A **left click** gives that part the keyboard. In the pane, the click also
  reaches a program that uses the mouse.
- A **middle click** pastes. If your clipboard tool stops answering, spyc says
  so and goes on.
- A **right-click** opens the menu of what it lands on.

While the mouse is on, your terminal can't select text on its own. Hold
**Shift** to let it (**Option** or **Fn** in iTerm2), or type `:mouse off`. To
copy with no mouse, use `^a u` in the pane or `y` in the pager.

## Click

- **A pane tab:** goes to that tab.
- **A project on the status bar:** goes to it, as `Space N` does. If the bar is
  too short to show them all, it shows a count, such as `2/4`. Click that to
  list the projects, as `Space j` does.
- **A folder in the status bar's path:** goes up to it, as `u` does, with the
  cursor on the folder you came from. `/` is the root and `~` your home
  directory. The folder you are in does nothing, and nor does a name cut short
  to fit.
- **The agent on the status bar:** gives the pane the keyboard.
- **`⚠N` on the status bar:** opens `:stderr`, the log of what spyc's stderr
  received.
- **The background tasks' tags:** opens the task viewer on the newest task, as
  `gB` does. The tags are `[N●]` on the divider, or `bg:` on the status bar when
  no pane is open.
- **`^a >` or `^a Del` on the pane's divider:** sends or drops the lines that spyc
  holds [for a shell](pane.md#paste-lines-into-a-shell), as the key does.
- **The `y` or the `n` of a question's `[y/N]` or `(y/N)`:** answers it, as the
  key does. In a pop-up, click any key it shows, such as `[y]` or `[Esc]`. A
  click anywhere else leaves the question open, and the screen's border pulses so
  that you see it. A question you answer with `Enter`, such as removing a
  worktree, needs the keyboard.
- **Beside a pager** that is a box in the middle of the screen: closes it, as
  `q` does, and nothing else. The box's border and title don't close it.
- **The `=` or `#` left of a file or a directory:** opens a list of [the agents that
  claimed it](browsing.md#files-an-agent-has-claimed), or something in it. Click one to go to
  its tab. A drag from the mark selects rows, and a double-click opens the row, as from its
  name.
- **A file row, twice:** see [Select and copy](#select-and-copy).

To move a project, drag its label along the status bar, as `:order` does. The
press goes to that project, and the other labels make room as you drag. Let go
where you want it. Drag it back to undo. You can't drag the count.

To move a tab, drag its label along the divider in the same way, as
[`:tab-order`](pane.md#put-the-tabs-in-order) does. It stays in its project.

While you hold a label, it is underlined and changes colour, a project's to
amber and a tab's to teal: as soon as you start to drag, or after a fifth of a
second if you hold it still, so a quick click shows nothing new. It goes back
when you let go, press another button, or after 30 seconds without the mouse
moving, in case spyc never heard you let go. With colours off (`C`) the
underline still shows it, and a tab's label is no longer in reverse video. With
only one project or one tab open, or room on the status bar for only one
project's label, there's nothing to drag past, and a label you hold doesn't
change.

## Scroll

Over a file list the wheel moves the cursor, and over a pager it scrolls the
text, or the [outline](pager.md#see-the-outline-beside-the-text) beside it. Over
the pane it depends on the program:

- **vim, htop and other programs that use the mouse** get the wheel themselves.
  So does claude in `/tui fullscreen`.
- **agy** scrolls its own output.
- **codex** can't scroll its chat, so the wheel uses its transcript, the view
  `^T` opens. A few ticks up open it. Then the wheel moves by lines, or by pages
  if you keep going. A scroll down never opens it, and a scroll down at its end
  closes it again. The wheel can't bring back an old prompt.
- **claude in its default mode, and a shell:** a few ticks up open spyc's own
  scrollback, as `^a v` does.

To change what happens for the last two, set
[`pane_scroll_view`](../config/mouse.md#the-wheel-over-an-agent-pane_scroll_view).

## Select and copy

Drag to select, and let go to copy.

- **In a pane,** the pane holds still while you drag, even if an agent is
  writing. It catches up when you let go. A click there still reaches the agent.
  The highlight stays until the pane shows something new or you type.
- **In a program that uses the mouse,** such as vim or htop, a plain drag goes
  to the program. **Ctrl+drag** selects through spyc in any pane, also where the
  program can't select, such as Codex's queued questions. Hold Ctrl when you
  press. See [Selecting text](../config/mouse.md#selecting-text) for what your
  terminal must allow.
- **In the file list,** you copy the names of the rows. Hold **Ctrl** when you
  press to copy absolute paths, with the host in front if the list is on one
  (`buildbox:/srv/app/a.rs`). A click only moves the cursor: if you let go on
  the row where you pressed, spyc copies nothing. To copy the path of one file,
  press `yf`. A drag never changes your picks.
- **On a line of spyc's own,** you copy the part you drag over, such as a branch
  name. This works on the status bar, the divider, the prompt row, the activity
  monitor and the agent strip. Start on text that a click does nothing with. A
  drag from a folder in the path does what a click there does, and one from a
  project or a tab's label moves the project or the tab. A click copies nothing,
  and a message stays up after you copy part of it. The mark goes when another
  folder opens.
- **In a pager,** you copy the text alone, never the line numbers, times, marks
  or border. If you let go over the line numbers, the selection goes to the
  start of that row. The title says how many lines you copied. In a Markdown
  file, `m` chooses whether you copy the page as shown or its source.

A double-click does more:

- **Double-click a file row** to open it, as `Enter` does. A directory opens, a
  file opens in the pager and an image fills the screen.
- **Double-click the status bar, the divider, the prompt row or the activity
  monitor** to copy the whole line, such as an error with all its causes. spyc
  adds ` (copied)` to a message, but never copies that.
- **Double-click the session's name on the status bar** to rename the session: the `:`
  line opens with `name` and that name on it. One click there does nothing.
- **Double-click the agent strip** to see where its figures come from, as
  `:agent hud dump` does.

## Right-click: the menu of what's under it

iTerm2 keeps a plain right-click for itself, so hold **⌃** while you right-click
there. [Which right-click reaches
spyc](../config/mouse.md#which-right-click-reaches-spyc) has other terminals.

A file row, the pane, its divider and a pager also take the keyboard when you
right-click them.

- **A file row:** the cursor moves there and the entry's menu opens, as `.`
  does. You can open, edit, pick, copy, move or remove it, see its git changes,
  send it to the pane and more. Some files have rows of their own:
  - A Makefile (`GNUmakefile`, `makefile` or `Makefile`) has `make target …`,
    which opens the [make menu](shell.md#make-targets). Click a target to run
    it.
  - The menu of a file or a directory with [an agent's
    claim](browsing.md#files-an-agent-has-claimed) starts with a line for each agent, which
    goes to its tab.
  - Inside an [archive](archives.md), the menu ends with `:archive unmount`, and
    with `:archive write` and `:archive discard` while there are changes.
- **The pane,** while its program runs: the active tab's menu, as `^a .` opens
  it. You can restart, suspend, fork, rename or close the tab, zoom, scroll back
  and more.
- **A pane tab's label:** goes to that tab and opens its menu. On a tab that a
  restore left unstarted or ended, the menu has `:start-held`. It starts all
  such tabs in the project, once you press `y`.
- **The pane divider,** past the last tab or on the directory: the `pane tabs`
  menu. You can open a new tab, go to the next or previous one, zoom, grow and
  shrink.
- **The background tasks' tags** (`[1●]`, or `bg:1●` with no pane open): the
  `tasks` menu. It has the task viewer (`gB`) and each task. Click a task to
  bring it back, as `:fg N` does. You see only the task viewer while a `!`
  command runs in the pager.
- **The divider of a split:** the `split` menu. You can change its height, go to
  the left or right column, dim the one you aren't in and close the preview or
  column `b`.
- **The agent strip,** on under an agent's pane unless you turned it off: the
  `agent strip` menu. You can hide the strip (`:agent hud off`), show two rows
  or four and see where each figure comes from. The size in force is marked. In a
  small pane you may see fewer rows than that, as the strip leaves the agent room
  until you name a size. Choose the marked one to do so. The keyboard stays where
  it was.
- **An open pager:** a menu with the pager's title. See [below](#in-a-pager).
- **A part of the status bar:** see [below](#on-the-status-bar).
- **Anywhere else** opens the leader menu, as `Space` does in the file list.

A full-screen view, such as the finder, quick select, harpoon or an image, does
nothing with a right-click.

### On the status bar

- **A project:** goes to it and opens its menu. You can close it (`Space x`), go
  to its project home (`Space p`) or make the current directory its project home
  (`Space P`). Then come the rows for all projects: list them (`Space j`), open
  one (`Space n`), go to the next or previous (`Space ]`, `Space [`) and, while
  an agent waits, go to the agent that needs you (`Space !`). With one project
  open, there is no row to close it or to go to another.
- **The count of projects** (`2/4`): the rows for all projects alone.
- **The git part:** list the worktrees (`Space w l`) or make one (`Space w n`),
  see the changes (`gd`, when there are any) and see the whole branch's changes
  since it left its base (`gM`, see [Pager](pager.md)). At the root of a linked
  worktree with no changes that no session has claimed, you can also delete it
  (`Space w d`).
- **The agent:** gives the pane the keyboard and opens the active tab's menu.
- **The session:** see its info (`Space s`) or rename it (`:name`). To rename,
  spyc opens the `:` line with `name` and the session's name on it. The line
  isn't run until you press `Enter`.

### In a pager

- **A running `!` command:** move it to the background (`^Z`), interrupt it
  (`^C`) or kill it (`^\`). Right-click anywhere on the screen.
- **The task viewer** (`gB`): what its task allows. You can interrupt it, bring
  it back (`:fg N`), move it to a pane tab (`:task-to-pane N`), pause or
  continue it (`S`, `C`) and go to the next or previous task (`]t`, `[t`). If
  the task is detached, you can take it back (`C`) or drop it (`:task-drop N`).
  To type one of the `:` commands yourself, close the pager first, since `:` in
  a pager goes to a line.
- **Any other pager,** such as `^a v` or a `D` file: save (`s`), where its text
  can be saved, and close (`q`).

## Use an open menu

Click a row, or move to it with `↑` and `↓` and press `Enter`. `Esc` closes the
menu. You see a row only where it applies. For example, there is no `e` on a
directory, no harpoon outside a repo or a project home, no suspend on a shell
tab, no fork before an agent has a conversation, no pause on a paused task and
nothing that an archive refuses.

- **A row that opens another menu,** such as `worktree` in the leader menu,
  opens it.
- **A row for several keys,** such as `1-9`, tells you the keys and stays open.
  Type the one you want.
- **A count:** you can type a count first, as in `3` and then a click on `d`.
- **A tall menu** flows into columns. `←` and `→` move to the same line of the
  next column, or to its last row, and stop at the outer columns.

A click outside the menu closes it and does nothing else. Nothing under the menu
gets your clicks. The wheel closes the menu of a file, a tab or another thing
you right-clicked. Beside the leader menu or the menu of a chord, it scrolls and
the menu stays.

Any other key closes the menu and then does what it always does. So the key on a
row does what the row says, a letter typed in the pane still reaches the agent,
and `?` lists every key. There are two exceptions:

- In the make menu, a letter filters the targets.
- In a pager's menu, keys go to the pager, `?` too. If a `!` command is running,
  they are typed into the command.

### Learn the keys

Each row shows the key that does the same. If you [bound your own
key](../config/keymap.md), it shows yours. If you gave the usual key another
job, the row shows no key, even if a second key still works. A key with `(list)`
works from the file list.

After you click a row or press `Enter` on it, the prompt row names its key, such
as `gg  top of column` or `^a n  next pane tab`. If the action has a message of
its own, the key comes first: `^a z · zoom: pane (^a z to exit)`. A click on a
project or on the tasks' tags names its key too.

Once you have used an action's key three times, spyc stops naming it. Clicks
don't count, and the rows keep their keys. spyc remembers this across runs and
projects. `:hints` lists the keys you have learned, and `:hints reset` starts
again.

Until you open your first menu, spyc shows the key for it: on the prompt row, or
as `. menu` at the end of the status bar when the prompt row has no room or a
zoomed pane covers it. From the pane it is `^a . menu`, and with a key of your own
it names that one.

`[ui] menu_hints` keeps the hints for good, turns them off or changes the three
([configuration](../../CONFIGURATION.md)). `:hints off` turns them off until
spyc ends.
