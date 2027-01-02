# Browsing files

Part of spyc's [feature reference](../../FEATURES.md). The file list and what acts on it: browsing, selection, file operations and their safety net, and the ways back to a place.

This page is about the file list: how to move through directories and open files, pick
some, copy, move or remove them, and get back to a place you were in.

It uses a few words in spyc's own sense:

- The **pane** is the terminal in the lower part of the screen, where your agents and
  shells run. [The agent pane](pane.md) has its own page.
- A **column** is one of the two file lists you can have side by side, `a` and `b`.
- A **pick** is a file you select with `t`. Most commands act on your picks, or on the
  file under the cursor when you have none.
- **`PROJECT_HOME`** is the directory your project belongs to ([how it is
  set](projects.md#project-home--session-name)).

`^a` means `Ctrl+A`, and `^a j`, also written `^a-j`, is `^a` and then `j`. Other words are
in the [glossary](../GLOSSARY.md), and every key is in the [key
reference](../KEYBINDINGS.md).

## Directory browsing

The list has as many columns of names as fit your terminal. Directories, executables,
symlinks and files each have a colour. `hjkl` or the arrows move the cursor.

- **`Enter`** goes into a directory, or shows a file in the [pager](pager.md), spyc's
  built-in viewer. It goes into a zip file or a tarball too ([Archives](archives.md)).
- **`e`** or **`v`** goes into a directory, or opens a file in your editor over the whole
  screen. That is `$VISUAL`, then `$EDITOR`, then `vi`.
- **`u`** or **`-`** goes up to the parent directory, with the cursor on the one you left.
- **`~`** or **`Home`** goes to your home directory. In a list on another host that is
  [your home there](pane.md#folders-on-a-host).
- **`dd`** removes your picks, or the file under the cursor, once you answer `y`. `3dd`
  removes the entry under the cursor and the two below it, picks or no picks. What you
  remove goes to the [graveyard](#graveyard--soft-delete-recovery). Another key after the
  first `d` cancels. If the files to remove change after the first `d`, nothing is removed.
  Your `y` is for the files you saw. If another file or a folder has come to the path of one
  since, spyc leaves it there and says so. A file that was only written to is removed.

The cursor stays on its file when the list changes around it: an agent writes a file
above it, one is deleted, or you `:sort`. If its own file goes, it stays on its row.

### See a picture

`Enter` on a PNG, JPEG, GIF or WebP shows it full-screen. spyc looks at what is in the
file, not at its name. So a screenshot without an extension shows as a picture, and text
misnamed `.png` opens as text. A photo taken with the phone or camera on its side shows,
and copies, the right way up.

| Key | What it does |
|---|---|
| `y` | Copies the picture |
| `Y` | Copies its path |
| `b` | Shows it as base64 text |
| `o` | Opens it in your system's viewer |
| `s` | Says where the file is, since it is on your disk already |
| `q` | Closes it |

A picture [on another host](pane.md#files-on-a-host) shows the same way.

A large photo takes a moment to copy. The keys work meanwhile, and spyc says
`image copied to clipboard` once it is there.

This needs a terminal that can show images. Another shows the picture in coarse blocks of
colour, and `o` is the way to see it properly. `o` does that only in this view: in the list
it switches a [mask](#ignore-masks--filtering).

### Keep the pane in sight

`V` and `D` open the file under the cursor above the pane, in place of the list.

- **`V`** opens your editor there. `^a j` and `^a k` still move the keyboard to the pane
  and back, and `^a h` and `^a l` between two columns. The other pane commands, such as
  a new tab, wait until you quit the editor.
- **`D`** opens the pager there, with the same colours, rendered Markdown and hex dump as
  `Enter`. It shows a picture as a hex dump. A good way to work: press `D` on a
  doc, `^a-j` into the bottom pane to do work, `^a-k` back to
  scroll the doc. A file over 64 MB opens in `$PAGER` there instead.

### Go to a path or find a file

- **`J`** asks for any path, `~` and `$VAR` included. In a list on another host it is
  [a path there](pane.md#folders-on-a-host). `Tab` completes it from the disk.
  If nothing there matches, `Tab` tries the directories you have visited, those you use
  most and latest first.
- **`J` with nothing typed** offers the newest path that the active tab printed, dimmed.
  It is the one that `gf`, the key for going to a path in the pane, would find. `Enter` goes
  there, and for a file that is its directory with the cursor on it. `→` or `End` lets you
  edit it, and typing replaces it. In a Codex tab, a path in the message you are typing
  doesn't count ([output navigation](../HARNESS.md#output-navigation)). The prompt opens at
  once, even when the path is on a disk that has stopped answering.
- **`F`** finds a file by some letters of its path, such as `brmd` for `browsing.md`. It
  looks through the column's worktree, or `PROJECT_HOME` outside a repository, or else the
  current directory. The best matches come first. The arrows move, `Enter` goes to the file
  and `Esc` cancels. Files that `.gitignore` names, and hidden ones, are left out. There is
  no index to build: spyc reads the tree when you press `F`. In a list on another host it
  finds [names on that host](pane.md#find-a-file-on-a-host).

## Git markers

Two characters to the left of a name say what Git sees. The first is the staged
change and the second the unstaged one, in the places `git status -s` uses. The marks are
spyc's own:

| Mark | What it means |
|---|---|
| `~` | modified |
| `+` | added |
| `-` | deleted |
| `>` | renamed |
| `?` | untracked, so new to Git |
| `!` | conflicted |

So `~ ` is ready to commit and ` ~` isn't staged yet. `~~` is staged, then edited again.
`>~` is a staged rename with unstaged edits. ` ?` is untracked and `!!` is a conflict. Each
mark has a colour of its own: amber for modified, green for added and untracked, red for
deleted, lavender for renamed and bold red for conflicted. On the cursor's red bar, the red
ones take the name's colour, so that you can see them. A directory shows ` ~` when a tracked
file in it has changed, or ` ?` when it has only new files.

In `git status -s`, `!!` is an ignored file, which needs nothing from you. In spyc it is a
merge conflict, which does. An ignored file has no mark at all.

A tracked file whose name you change only by case, `notes` to `Notes` on a Mac, keeps its
marker, though Git still has it by the old name. Its diff and its blame (`gd`, `gu`, `gD`,
`gm` and `gb`) are there too.

- **`]g`** and **`[g`** go to the next and the previous file or directory
  with a marker, and round from the end to the start. With none, spyc says
  `no git changes in this directory`.
- **`:why-git`** shows how each column's markers were last brought up to date. Use it the
  moment they look wrong. For a file with no marker, `git check-ignore -v FILE` names the
  rule that ignores it. If the repository's disk doesn't answer, the report waits for it, and
  asking again starts no second one.

### Files an agent has claimed

An agent can claim the files it works on ([Share files with other
agents](agents.md#share-files-with-other-agents)). In a project with an agent's tab, there is
a column for that to the left of Git's marks:

- `=` means that an agent claimed the file, or a file in that directory.
- `#` means that several agents did.

The status bar and the row's menu (`.`) say who:

- **On a file,** the status bar says `claimed:claude@2`: the agent in tab 2.
- **On a directory,** it says `claims inside: claude@2` for a claim on something in it, and
  `claimed:` for one on the directory itself.
- **The menu** starts with a line for each agent: the key that goes to its tab, its name, what
  it does with the file and how long ago it said so. An old claim may be one it forgot. For a
  directory it also names the files. An agent of another project has that project's name before
  its own, and no key: choose its line with the arrows and `Enter`, or click it.
- **Below the rule,** the menu's first rows drop a claim: `drop claude's claim` for each agent
  under `Claimed by:`. spyc asks first, naming the agent and how many paths the claim has, and
  says so when a merge that waits on it would go on. An agent that ends while the menu is open
  loses its line. On a short screen these rows give way before the menu's own do.
- **Click the mark** for those lines alone. `j` and `k` move there too.

```
┌ earlier.rs · ? all keys ─────────────────────────┐
│ Claimed by:                                      │
│    ^a 1  jar_campaign   editing · 2 weeks ago    │
│    ^a 2  claude         merging · 3 min ago      │
│          web › claude   editing · 1 h ago        │
└──────────────────────────────────────────────────┘
```

Of more than five agents it names four, and the last line opens the list of every claim
(`:agent registry`). On a short screen the menu keeps its own rows and says less of the
claims, down to one line: `Claimed by: ^a 1 jar_campaign and 2 more`. When its rows fill
the screen, its top border says it, `claimed: ^a 1 claude +2`, and you can click the agent or
the count there. The column comes and goes only when you change directory, page, filter, sort
order or size, so a claim never moves the names. [Which claims mark a
row](../AGENT_ORCHESTRATION.md#inspecting-it) has the details.

### When a marker is late

spyc marks a change in the directory you are in, or below it, by itself. For a change
elsewhere in the repository, such as an agent's edit to `docs/` while you look at `src/`,
it looks again:

- when an agent in the pane stops working. The `*` by the branch catches up then too.
- when you go up, or to a directory that isn't below this one
- when you press **`^L`**, which looks without leaving

In a very large repository, a change made within about a second of such a look can stay
unmarked until `^L`.

`^L` also reads the directories on screen again. Use it if a file is ever missing. spyc
lists a file made just as you arrive once it has begun to watch the directory, and that
can take a moment in a very large tree. On a disk that doesn't change a directory's date
when a file is made in it, only `^L` finds one made in that moment.

## Two columns

The file area can split in two: a preview of the file under the cursor, or a
second file list. The left side is called `a` and the right side `b`.

| Key | What it does |
|---|---|
| `^s \|` or `^a \|` | Opens a preview of the file under the cursor. With a preview open, it shows the file you have moved to, or closes if that is the same one or a directory |
| `^s r` | Opens what you closed last on the right again, as it was: a preview or a second list |
| `^s n` | Opens a second file list on the right |
| `^s x` | Closes the second list |
| `^s f` or `^a f` | Switches the split between full height and the top only |
| `^a a` or `^a h` | Moves the keyboard to the left side |
| `^a b` or `^a l` | Moves the keyboard to the right side |
| `^a +` and `^a -` | Make the right side wider or narrower, while either side has the keyboard |

The `^s` keys work in the file list only. In the pane, `^s` goes to the pane's program, and
in a preview to the pager. The `^a` keys work there too. Some SSH and serial links use `^s` to
stop the output and catch it before spyc sees it.

**Heights.** The split has two shapes. At *full height*, the line between the columns runs
down the whole screen, and the pane is under the left one only. At *top only*, the split
stops at the pane, which keeps its full width below. The width and the side you are in stay
as they were. A preview opens at full height unless you set `vsplit_mode = "top_only"` under
`[layout]`, and a second list always opens at top only.

**Moving.** The line between the columns is bright beside the one that has the keyboard,
and muted elsewhere. At full height it is bright beside the pane too, when you are there.

From the pane, `^a k` goes back to the column you were in. At full height, `^a b` and `^a l`
go straight to `b`, and `^a a` or `^a h` then takes you back to the pane.

### Preview a file

The preview opens at half the width, with Markdown rendered. When the file is saved, in
any editor or by an agent, the preview shows the new text and keeps your place,
your search and your folds. A Markdown, JSON or CSV file that you turned to its source with `m`
stays that way. After you change its width, rendered Markdown wraps to the new width at the
next save.

A directory has no preview. On one, `^s |` warns you, or closes an open preview.

If you close a preview by accident, press **`^s r`** in the file list. It opens again as it
was: the file, your place in it, the side `m` chose, the search, the folds, and the split's
width and height. The side that had the keyboard has it again. This works however the preview
closed.

- If the file has changed since, you see the new text. If it is gone, you see the text it
  had, and the title says why. The text of a large file is read again, so there spyc can only
  say that it is gone.
- spyc keeps only what you closed last on the right in each project, a preview or a
  [second list](#a-second-file-list), until you quit or run `:upgrade`. So if you open a second
  list over a preview and then close it, `^s r` opens the list.
- To show another file in the preview doesn't close it, so `^s r` doesn't bring back the file
  before.

### A second file list

`b` is a whole file list. It has its own directory, picks, filter, sort order, Git markers
and harpoon. It opens in `PROJECT_HOME`. What changes on the disk shows in both
columns, whichever has the keyboard.

Commands act on the column you are in:

- moving, `V`, `D` and file operations such as `+` and `O`, which makes a new file
- the directory where `!`, `;` and `$` run
- what agents see
- `F`, `:grep`, the agents' searches and harpoon, which all use that column's worktree. So
  `b` in another worktree searches its own files, and has its own harpoon.

`gw` takes the column to the top of its worktree, and `Space p` to `PROJECT_HOME`. To close
`b` use `^s x`, not `^d`. If its folder is still opening, what you typed for it is dropped,
and spyc says so. `^d` twice [detaches](projects.md#detaching-and-attaching), and the
split comes back with the session.

**`^s r`** opens a second list you closed again as it was: its directory, the file the cursor
was on, the picks that are still there, the filter, the sort order, what it hides, and the
split's width and height. The side that had the keyboard has it again. A pager or an editor
that was open in the list doesn't come back.

- If the directory is gone, spyc says so and opens nothing. Press `^s r` again once it is back.
- If the list was inside an archive, it opens in the directory that holds the archive, with the
  cursor on it.
- A pick stays out if its file has gone, or if another file has its name by now. spyc says how
  many stayed out. Some editors make a new file each time they save, so a file saved in one
  is no longer picked.
- You can type for the list while it opens. If a pick or the file under the cursor isn't there
  any more, or the list opens beside its archive, what you typed is dropped, so that a `dd`
  is never of another file.

### Switch to another worktree

A worktree is a second working directory of the same repository, on a branch of its own.
**`W l`** lists them, and `Enter` takes the column you are in to one. To see it beside
your main branch, go to `b` first.

- `j`, `k` and the arrows move. `gg` and `G` go to the first and the last.
- A number and then `Enter` goes to that row, such as `12 Enter`. The number shows at the
  foot while you type it, and `Esc` drops it.
- `/` searches, with the cursor on the match. `n` and `N` go to the next and the previous.
- `H` or `F1` explains the list's columns and its keys.
- `s` sorts the list by when each worktree was last updated, with the cursor still on the
  worktree it was on.

The main worktree comes first, marked `(main worktree)`. The others follow, the one
updated last first. Each row has the branch, cut with `…` past 40 columns, and when the
worktree was last updated, in local time and how long ago. That is its newest commit,
checkout or change to a file or directory that Git doesn't ignore. So a build into
`target/` doesn't count. `← current` marks the worktree that the column is at the top of.

Finding those times takes a look at every file, so the list waits for them for a moment
only. When they aren't all in by then, it opens in the best order known. A `…` stands for
each time still to come, and `?` for one that couldn't be found out, as when the system has
no thread left for it. A worktree whose folder is gone shows `—`.

Once the list is open, no row moves and no number changes by itself. The times fill in where
the rows are. When they show that another order is the right one, the title says so, and `s`
puts the rows in it. The next `W l` begins in the order found last.

A worktree on a disk that doesn't answer keeps its `…` until the disk does. The worktrees of
other repositories don't wait for it, nor do those of the same one, unless they are in the
same folder as many that don't answer.

You can type on before the list is there: what you type after `W l` goes to it, so
`W l 2 Enter` takes you to the worktree updated last. When not every time was in as the list
opened, a number begun before then opens nothing yet. The cursor goes to its row, and a
second `Enter` opens it. `Esc` before the list is there gives it up.

An agent can do this too. It can make a worktree, open it in `b`, work there and remove it,
while `a` stays on your main branch ([Worktree tools](agents.md)).

## Picks and inventory

A **pick** selects files in this directory for the next command. The **inventory** keeps
copies of files, to put down somewhere else later.

### Pick files

- **`t`** picks the entry under the cursor, or drops the pick.
- **`T`** picks by a pattern, such as `*.rs`.
- **`^T`** picks everything shown, or drops all picks when everything is picked.
- **`]p`** and **`[p`** go to the next and the previous pick, and round from the end to the
  start. They pass over a pick that a filter or a mask hides. With none to go to, spyc
  says `no picks in this directory`.

On a Mac, a file that another program renames only by case, `notes` to `Notes`, stays picked.
If `Notes` is another file, which came where `notes` was, the pick ends.

Picks end when you leave the directory. File operations act on them, and in a shell command
`%` [stands for them](shell.md#shell-integration).

### Carry files in the inventory

- **`yy`** copies the picked files, or the one under the cursor, into the inventory. It
  takes files only, not directories.
- **`p`** puts them all in the current directory, or only those you tagged, and takes them
  out of the inventory. If you press it while `yy` still copies, it waits for that.
- **`Y`** takes the file under the cursor out of the inventory.
- **`z`** empties the inventory into the graveyard, without asking.
- **`i`** shows the inventory in place of the list, or goes back to where you were in it.
- **`^a i`** sends the text of the same files to the pane, and keeps them.

The inventory is in `~/.local/state/spyc/inventory/`, so it is there in your next session
too.

In the inventory view:

- **`t`** or **`Space`** tags an item, so that you can put down only some.
- **`p`** puts the tagged items down, or all of them when you tagged none.
- **`x`** or **`d`** sends the item under the cursor to the graveyard.
- **`Esc`** goes back to the directory.

An empty inventory says so, with the key that takes files into it and the one that goes back.

If you yank a file again while `x`, `d`, `Y` or `z` still sends its older copy to the
graveyard, the item stays, with the newer text.

`p` never replaces a file. It keeps an item in the inventory when:

- a file of that name is there, or another program saves one meanwhile
- the disk is full, or something else fails
- it is cut short, as when the terminal closes
- you yank the file again meanwhile: the item has the newer text

No part of a file is left behind. As with [`c`](#file-operations), spyc makes the file in a
hidden `.spyc-copy-` folder, and it gets its name once it is whole. Its item leaves the
inventory at that moment, whatever becomes of the other files you put with it. On a disk
that refuses the file's permissions, spyc puts it without them, no more open to others than
the item was, and says so.

One item that fails doesn't stop the rest. spyc says how many weren't put, how many lost
their permissions, and why the first one did:
`1 of 3 not put, 2 lost their mode: a.txt already exists`.

### Copy text to the clipboard

The other `y` keys copy text to the system clipboard. In a list on another host, `yf` and `yd`
put the host in front, as in `buildbox:/srv/app/a.rs`:

| Key | What it copies |
|---|---|
| `yf` | The absolute path of the file or directory under the cursor, or of all picks, one a line. Handy for `git restore $(pbpaste)` |
| `yd` | The absolute path of the column's directory. In an archive, that is the path inside it, such as `/work/pkg.zip/src` |
| `yp` | What the pane shows |
| `yP` | The last prompt you typed into the pane |
| `ya` | The pane's output, up to its last 10,000 lines |

**`:yank-lines 150`** copies the newest 150 lines of the pane, scrolled off or not. Blank
rows below the last text don't count, and if there are fewer lines it takes them all. To
give it a key, add a line to `keymap` in your `~/.spycrc.toml`
([Keymap](../config/keymap.md)):

```toml
keymap = ["map <F6> command yank-lines 150"]
```

macOS uses `pbcopy`. Linux needs `wl-copy` for Wayland, or `xclip` or `xsel` for X11
([INSTALL.md](../../INSTALL.md#clipboard-helper-linux-only)). Without one, spyc says what
to install. Over SSH, spyc asks your terminal to do the copy, with an escape sequence
called OSC 52. `[clipboard] via` chooses the way yourself, and `[clipboard] command` or
`$SPYC_CLIPBOARD` names a command of your own
([CONFIGURATION.md](../../CONFIGURATION.md)). Every way of copying text goes through these,
such as a mouse drag, Quick Select (`^a u`) and `Y` on a picture.

spyc says `copying to the clipboard…`, and then `yanked`, or `copied` for a drag, once the
program that does the copy has all of the text. If it fails, spyc says why. If that program
never reads the text, your next copy ends it, and that copy is the one you get. If it hasn't
read your last copy when spyc ends, spyc says that the copy may not be on the clipboard.

Some programs stay to serve the text, as `xclip -quiet` does. spyc pauses one while it makes
your next copy. It ends once that copy is on the clipboard, and serves on if that copy fails.
One that can't be paused, as an X11 one on macOS may be, ends before your next copy is made. A
command of your own shares
spyc's terminal, as `kitten clipboard` needs.

## File operations

These act on your picks, or on the entry under the cursor.

- **`c`** copies to a place you type.
- **`M`** moves, or renames. `%` stands for each file's own name, so `%.bak` renames every
  pick.
- **`R`** removes, after a question, as `dd` does.
- **`+`** makes a directory.
- **`L`** shows size, dates, owner and more ([below](#see-sizes-and-details)).
- **`:chmod`** makes files executable, as `chmod +x` does.
- **`:filetype`** says what kind of file each one is.

`:chmod` and `:filetype` have no key, since few people need them often. To give one a key,
add a line such as `map f command filetype` to `keymap`, as above.

### Remove files

`R` asks first, and counts the files in the directories you picked:
`remove 2 file(s) + 1 dir(s) (recursive, 40 file(s))? (y/N):`. While it counts a large
directory it says `counting its files…`. `y` removes the same files, counted or not. On a
disk that doesn't answer it says so until the disk does. The count stops when you answer.

What you remove goes to the [graveyard](#graveyard--soft-delete-recovery). `:undo` and
`:graveyard` bring it back. A read-only folder of yours goes too, and comes back read-only. What
is in a folder you can't write to stays. A folder there keeps all that is in it: spyc asks before
it takes anything out, says `NOT removed` and why.

If something in a folder can't be removed, the rest of it may be gone by then. spyc says so and
names the folder. All of it is in the graveyard. `:undo` can't put it back while that folder is
there, so restore it elsewhere with `p` in `:graveyard`. spyc doesn't remove a folder with more
than 128 read-only folders in it, one in another: it says so and leaves all of it.

### See sizes and details

**`L`**, or `:longlist`, shows a table with a row for each file: name (`name -> target` for
a symlink), mode, size, date changed, owner, group, links, octal mode, bytes, blocks, inode
and the other dates. The name comes first, so when a row wraps, only the columns you seldom
need go to the next line.

On one directory, `L` shows its row and then a tree of what takes the space:

- Each entry has its size, its size on disk, its share of its parent and how many files it
  holds, the largest first. The numbers fill in while spyc counts.
- Each directory lists its 20 largest entries and sums up the rest on one line.
- A file with several hard links counts once. Links aren't followed, and other file systems
  aren't counted.

The tree opens two levels deep. `zr` and `zm` open or close a level, `zR` and `zM` all of
them, and `za` the directory at the top of the view.

### When a file of the same name is there

**`c` and `M` ask before they replace a file.** They ask once for all you picked, before they
write anything: `copy to ~/lib/notes? 12 files there would be replaced [y/N]`. One file is
named. `y` replaces them. Any other key leaves everything as it was, and picks again what you
had picked, unless you have picked others since. If you type the path of a file that exists,
spyc refuses instead: `'b.txt' is there already`.

A folder copied to where there is one of its name goes into that one, and leaves what only
that one has. Where no file would be replaced, spyc doesn't ask. A file counts when it would
be written again, though its text is the same.

**What is refused.** spyc puts no folder where a file is and no file where a folder is. `M` on
the same disk puts no folder where one is, unless that is empty: `not moved: 'old/notes' is
there already, not empty`. The name of a folder that is there means into that folder, also one
the list leaves out. The prompt says so while you type it: `into conf.o/`. It knows the folders
in your open columns, not others, and doesn't say it for a link.

`!cp -r conf conf.o` is not `c`. When `conf.o` is there, `cp` puts `conf` inside it, also when you
run the same line again.

If a mask hides what is in the way, spyc says so and names your key for it: `not moved:
'notes.o/notes' is there, hidden (o shows it), not empty`.

- With two columns that key acts on the one you are in. So for what the other one hides spyc
  says `hidden in column b (o there)`: go to that column and press it.
- A key is named only where it shows the file. If a filter (`=`) leaves the file out, spyc says
  `hidden by the filter`. While you look at the inventory or the graveyard it says `hidden in
  the list by a mask`.
- `p` says the same, and so do `:undo` and a restore from the graveyard. So does `c` or `M` of
  a file that is skipped for one there in another case.
- If you type `f.o/new` and `f.o` is a file, spyc names `f.o` and says that it is not a folder.
- Where the message has no room for the whole path, `:events` has it.

**While spyc counts,** in a large folder or on a slow disk, the prompt row says
`counting (Esc stops it)`. `Esc` or `^c` in the list stops it, with nothing copied.

**The question waits** while you type in the pane, a pager or another prompt, or are in
another project. Nothing is copied until you answer.

**A `y` counts once you have typed nothing for half a second,** as a key typed sooner may be
meant for the list. After a `y` the pause is a little longer, as a `y` may be held down.

- **Before that,** a `y`, `Enter` or a key that moves the cursor (`h` `j` `k` `l`, the arrows,
  `PgUp`, `PgDn`, `g`, `G`, `^f`, `^b`, `^u`) answers nothing. The question then says
  `still open: pause, then y`. Any other key is a no at once, and does its own work in the list
  too. The second key of a chord, as the `j` of `^a j`, does what the two do together. But a key
  that would remove, purge, empty or move something, set a mark, close a tab or a column or run
  a command of your own is only a no. spyc says `nothing copied`, and you type it again if you
  meant it.
- **After that,** a no does nothing more, whatever the key does in the list, the inventory or
  the graveyard. Only a key that begins something longer goes on with it: `:`, `/`, `=`, `!`,
  `;`, `c`, `M`, `J`, `F`, `T`, `+` and `O` open their prompts, `^d` twice detaches, and a count or the
  first key of any chord, as of `^a j`, `gg`, `'a` or `dd`, begins it. So `dd` asks whether to
  remove your picks, which are back, or the row under the cursor.
- `n` and `Esc` alone and `^c` are never more than a no. A paste is no answer.
- spyc counts the half second from when it sends the question to your terminal. Where the
  terminal is slow to show it, as over a slow link, a `y` that you typed before you saw the
  question can be a yes.

**Your `y` is for the files as they were when spyc looked.** One that came or changed since is
left as it is, and what was to go there is skipped: `1 not copied: src/a.txt (one came there
since spyc looked)`. The next `c` asks about it.

It is for the files you picked too. If another file or a folder has come to the path of one of
them since, spyc copies or moves nothing: `nothing moved: src/a.txt: the file there isn't
the one you were asked about`. `M` looks at this from when its prompt opened, also where it
would replace nothing. Press the key again to take what is there now.

In the inventory and the graveyard spyc doesn't look which file is at the path. On a FAT or
exFAT disk it knows a file only by when it was made.

A new folder that `c` makes has the mode of the one you copied, less your umask, as `cp -R`
gives it: the copy of a folder that only you can list is yours alone, from the start. One out
of an archive has the mode the archive gives it, and you can always write to it. A folder that
was there keeps its own mode.

You can copy a read-only folder again onto its copy, to bring that up to date with changed and
new files. spyc opens the copy to you for that long and then gives its mode back, also when the
`c` fails or you quit. If only the folder there is read-only and not the one you copy, it takes
nothing.

`c` replaces the old file once the new one is whole. A copy that fails, as on a full disk,
leaves the old file as it was and no part of the new one.

- A link there stays a link, and the file it leads to is replaced.
- A read-only file, another user's file and a file in a folder you can't write to are not
  replaced, and spyc says why. But a read-only file of yours that is already the same is
  left as it is. So when a `c` or an `M` fails partway, you can make it again.
- On Linux, a file that is mounted by itself can't be replaced, as `/etc/hosts` often is in a
  container: `Resource busy (os error 16): '/etc/hosts' (is something mounted there?)`. Use
  `cp`, which writes into it.
- The disk needs room for the new file while the old one is still there. A file on the same
  Mac disk (APFS) takes none, as the two share it.
- The new file has the mode of the one you copied, not that of the old one. So a copy of a
  file that all can read is one that all can read, also where the old one was yours alone.
- The file's other hard links keep the old text.
- If a link there leads back to what you copy, nothing is copied. spyc says
  `are the same file` or `cannot copy onto its own source`, with both paths.
- A link that you copy is made again as a link, and replaces nothing. If the same link is
  there, it stays. spyc refuses to put it where anything else is.

A `c` or an `M` that fails names the file it failed at.

**Access rules.** Some folders have an ACL, a list of who may do what that goes beyond the
usual permissions. A new file gets the ACL entries its folder gives to files, as any file
made there. One that replaces a file has what that one would have with the new text
written into it. On macOS that is the attributes, flags and ACL entries of the file you
copied and the entries the old one had from its folder. On Linux it is the old one's
attributes and ACL.

### What a copy leaves out

spyc goes on past what it can't bring, and names it. What had it stays picked.

**Two names that are one.** On a disk that ignores case, `Case` and `case` are one name. On
most disks, so are the two ways to write an accent. spyc brings the first and skips the
second, with all that is in it if it is a folder. It does the same with two files of one
name that you picked in different folders. It says how many it skipped and names the first
three: `1 not copied: src/case (Case is in its place)`. With more than three, `:events`
lists them all.

- **A file that is there under another such name is never replaced.** `case` doesn't replace
  `Case`, also when you make the same `M` again. Give it another name there.
- With two files of exactly the same name, a second `M` of the one that was skipped asks
  whether to replace the first.
- HFS+ writes accents its own way. spyc still knows a file that you copy there twice.
- In a folder that you may write to but not list, such as a drop box, spyc can't tell under
  which name a file is there. It brings what is new and skips a file whose place is taken:
  `one is there, in a folder you can't list`.

**Pipes, sockets and devices.** A named pipe is made anew, and spyc never reads it. A socket
or a device can't be copied: `not copied: 'run/app.sock' (a socket)`. The same goes for a
pipe on a disk that holds none, such as exFAT.
### What a move does

On the same disk, `M` is a rename. It replaces a file of the same name there even if that is
read-only, and a link itself rather than the file it leads to.

To change only the case of a name, or how its accent is written, type the new one for `M`:
`notes` to `Notes` renames the file or the folder. Linux may keep the old name on a disk that
ignores case, such as a USB stick. spyc then says that the two are the same file.

If the other column or another project has picked what you move, the pick follows it while that
list shows it by its new name, and ends where it doesn't.

To another disk, `M` is a copy, refused as above if a link there leads back, then a removal.
spyc removes a file or a folder here only once all of it has arrived there and is written to
that disk, so a power cut doesn't lose it. If something didn't arrive, or the disk can't
write it, it all stays, and spyc says which file and why. A file that another program changes
or adds meanwhile isn't removed. When you move several, spyc copies 256 MiB of them or more
before it removes any here, so that it waits for the disk once and not for each.

- **The copy keeps** each file's and folder's mode, group, times and extended attributes, as
  far as the other disk can hold them and you may set them. On macOS, a folder's ACL entries
  and flags aren't kept. A folder that was there already keeps what it has, also when you
  make a failed `M` again.
- **A group or attributes that couldn't be kept** don't stop the move. spyc says so once at
  its end, with the first file and how many more there are:
  `moved 3 item(s) to /media/usb; not kept: the group of src/a.txt and 11 more`. `c` says it
  too, for a file it replaced whose group you may not give.
- **What was left out stays here,** and so does all of the folder it is in:
  `all of src is kept`. The rest of that folder is on the other disk too.
- **An exFAT disk,** as many USB sticks are, may refuse to remove a file with an accent in
  its name that was made since you plugged it in. The file is copied and stays there too,
  and spyc names it: `copied, but the original couldn't be removed`. To remove it, plug the
  disk in again.

### When spyc ends during a copy

A copy runs in spyc itself, so it ends when that spyc does: when you quit, and at an
`:upgrade`.

- **The first `^d` after you start spyc,** or after `spyc -r`, ends it too, since a new spyc
  takes over there. Once you come back with `spyc attach`, a later `^d` only frees your
  terminal, and a copy goes on.
- **Closing the terminal** ends it as well, unless you came in with `spyc attach`.

spyc asks first wherever it can, but it can't when the terminal just closes. It asks for a
move, a put, a removal, an undo and a worktree being made or removed too. The files that had
arrived stay, and the one on its way goes.

Until a new file is whole, it is in a hidden `.spyc-copy-` folder beside its place. The list
leaves that out as it does every dotfile, and `a` shows them. A spyc killed with `kill -9`,
or ended while the disk doesn't answer, leaves the folder there. The next `c`, `p` or
restore of a file into the same directory removes it, except:

- one spyc was killed in the middle of making. If a `.spyc-copy-` folder stays after your
  next copy there and no spyc is running, you can delete it.
- one that another spyc is still copying into
- one you copy a file out of

On Linux, moving an entry of the [graveyard](#graveyard--soft-delete-recovery) to the system
trash also removes those in your home folder and the others that the trash is in.

One that can't be removed doesn't stop the copy. `:events` names it, and the next copy there
tries again.

On a Mac's own disk (APFS), a file in a folder that `c` has just made needs no hidden
folder: the system makes the whole file in one step, or none of it.

Some places can't have that folder: a directory that takes files and no folders, as an ACL
can say, or a path nearly as long as the system takes. There the new file itself is hidden
beside its place, as `.spyc-copy-` and six letters, or a shorter name where there is no room
for that. The old file is as safe, and the new one goes with a copy that fails or a spyc
that ends. But what a `kill -9` leaves there stays until you delete it.

Where an ACL lets nothing in the directory be deleted, spyc gives the old file an ACL entry
that lets you delete it, a moment before it is replaced. A spyc that ends just then leaves
the old file with it.

## Graveyard — soft-delete recovery

What you remove goes to the **graveyard**, compressed, and so do items you take out of the
inventory. It is at `$XDG_STATE_HOME/spyc/graveyard/`, which is
`~/.local/state/spyc/graveyard/` unless you set that variable.

- **`:undo`** brings back the newest entry, where it was. Each file or directory you
  removed is an entry of its own, so after removing three, `:undo` three times.
- **`:graveyard`** lists the entries, newest first. It has no key. To give it one, use
  `map <KEY> command graveyard`.

In the graveyard view:

- **`p`** restores the entry under the cursor into the current directory.
- **`P`** restores it where it was. If something is there already, spyc says so and
  restores nothing. Then use `p`.
- **`dd`** or **`x`** moves the entry to the system trash, without asking. It stays in the
  list until the trash has it, and you can go on working meanwhile.
- **`Z`** moves all of them there, after a `y`.
- **`Esc`** closes the view.

An empty graveyard says so.

When spyc starts and the graveyard is over 500 MB, the oldest entries go to the system
trash until it is under that. spyc says how many. They are uncompressed there, so you can
look through them in Finder or your file manager.

An entry leaves the graveyard only once what the trash has is written to its disk, so a
power cut doesn't lose it. If the disk can't write it, the entry stays and spyc says why. The
trash may have it too then.

On macOS, spyc asks Finder to move them. If Finder refuses, as when your terminal has no
permission to control it, spyc moves them itself. Finder may then have no "Put Back" for
them. If neither works, the entry stays in the graveyard and spyc shows Finder's reason.
If Finder doesn't answer, after about two minutes spyc says so and keeps the entry. Finder
may still have moved it, so look in the trash before you try again.

spyc doesn't ask Finder about a folder that is closed to writing, or when your temporary
folder is on a disk with no trash, where Finder could delete at once. It moves those itself,
or keeps the entry.

On Linux, that is the trash in your home folder: `Trash` in `$XDG_DATA_HOME`, or else in
`~/.local/share`. If it is in memory only (a tmpfs), a restart would empty it. So spyc moves
nothing there: the entry stays in the graveyard, and spyc says why. If the graveyard is on
the same tmpfs, as on a system that runs from a USB stick, a restart empties both, and spyc
moves the entry.

### What a restore brings back

The permissions, with the executable bit, and the time of the last change come back.
Extended attributes, ACLs and macOS resource forks don't, and the file belongs to whoever
restores it. A link comes back as a link. A folder that has the graveyard itself in it, such
as `~/.local`, is not removed.

Where nothing of its name is, a restore brings all of a file or a folder back, or none of it.
One that fails, as on a full disk, or is cut short, as when the terminal closes, leaves
nothing, and the entry stays in the graveyard. spyc unpacks it in a hidden `.spyc-copy-`
folder, as with [`c`](#file-operations). When spyc ends it waits a second at most for that
folder to go, so a large one may stay until the next restore, `c` or `p` there. Where the
paths would be too long for the system in that folder, spyc unpacks further up on the same
disk and moves the result into place.

The keys work while `p`, `P` or `:undo` restores, and the entry's row stays until it is
back. `:q` and the first `^d` ask first, as they do while a removal runs.

If a folder of the same name is there, it takes what it hasn't got. But if a file is in
both, nothing is restored, unless the two are the same: bytes, permissions and time. Then the
one that is there stays.

While spyc, or another spyc, still removes something, it can't be restored: `:undo` and `p`
say `it is still being removed`. Try again once that is done.

Into such a folder the parts go one by one. One that can't go in takes the others out again.
But if spyc ends in the middle, those that are in stay. The entry is still in the graveyard,
so the next `:undo` brings the rest. If you changed one of them meanwhile, that is a file in
both: spyc names it, and `p` restores the entry somewhere else. A quit asks first while an
`:undo` runs.

## Marks

A mark is a place you save under a letter.

- **`ma`** saves the directory and the file under the cursor as `a`. Any letter from `a` to
  `z` works.
- **`'a`** goes back there.
- **`''`** goes to the directory you were in before, as `cd -` does.
- **`` ` ``** goes to the start directory, the one you opened the project in. To choose
  another, press `gS` in it, or give its path to `:startdir`.

## Harpoon — pinned working set

Harpoon keeps a short list of the files you are working on, so that two keys reach each
one. It comes from ThePrimeagen's Neovim plugin. The list has up to nine slots for files
or directories, and spyc saves it on every change.

- **`Ha`** adds what is under the cursor at the end. Adding it twice changes nothing.
- **`Hx`** takes it out.
- **`H1`** to **`H9`** go to that slot: into the directory, or to the file with the cursor
  on it. They don't open the file, so you choose what comes next, such as `Enter`, `V`, or
  `^a s` to send its path to the pane. If the file is gone, spyc says so and keeps the slot.
  For one in an archive it still opens the folder that the file was in. If that archive is
  inside another one, open it yourself first.
- **`Hh`** opens the list.
- **`=h`**, or `:limit h`, shows only what is in the list. The directories on the way to it
  show too. If you pinned `src/foo/bar/hello.c` and are in `src/`, you see `foo/`. The
  filter ends as you go in, so type `=h` again there.

In the list that `Hh` opens:

- **`j`** and **`k`** move, and **`g`** and **`G`** go to the first and the last.
- **`K`** and **`J`** move the slot up and down.
- **`dd`** takes the slot out. Another key after the first `d` cancels.
- **`1`** to **`9`** or **`Enter`** goes to the slot and closes the list.
- **`q`** or **`Esc`** closes it.

Each worktree has its own list, and the column you are in says which. So a second column in
another worktree never takes you to the wrong copy of a file. Outside a repository the list
is `PROJECT_HOME`'s. With neither, the `H` keys only show a hint. The lists are in
`$XDG_STATE_HOME/spyc/harpoon/`.

## Ignore masks & filtering

Two masks hide files you seldom want to see. Both are on when spyc starts.

- **`a`** switches the first, which hides dotfiles.
- **`o`** switches the second, which hides what builds make, such as `target` and `*.o`,
  and `.git`. So to see `.git`, switch both.

A file that a mask hides still has its name: a `c`, an `M` or a `p` that is refused for one
says [which key shows it](#when-a-file-of-the-same-name-is-there).

When the masks hide everything in a directory, the list says how many entries are hidden and
which key shows them. When nothing matches a filter, it says that too.

You can choose the patterns of each in `.spycrc.toml`
([CONFIGURATION.md](../../CONFIGURATION.md)).

A **filter** hides what doesn't match for a while. Press `=` and type:

- **`=env`** shows the names that hold `env`, in any case. `=*.rs` is a pattern, `=^2026`
  shows names that start with `2026`, and `$` at the end matches the end of a name. This is
  how `/` matches too. `=*.sh` finds the scripts you can run too, though the list puts a `*`
  after their names. The `/` after a directory's name counts: `=*.d` misses `conf.d/`, and
  `=*/` shows directories only.
- **`=!`** shows your picks only.
- **`=git`** or **`=g`** shows only what `git status` lists: modified, staged, untracked,
  deleted, renamed and conflicted files, and the directories that hold them. It follows Git
  as files change.
- **`=h`** shows only your [harpoon](#harpoon--pinned-working-set) and the directories on
  the way to it.
- **`=`** and nothing else clears the filter.

The status bar shows the filter. It ends when you change directory.

## When a folder is slow to open

A folder on a disk or network share that answers slowly, or not at all, holds
nothing else up. The panes, the `^a` keys and other projects go on. The list stays
on the folder you are in, and after a moment the prompt row says `opening`.

- **What you type at the list waits** for the folder you asked for. So `Enter` and then
  `dd` asks about a file in the new folder, never in the one you are leaving. If the folder
  can't be opened, or you go to the pane, the other column or another project first, those
  keys are dropped. So is what you type before spyc shows that it failed. A file reached by a link then stays closed, so no editor takes the
  keyboard from you.
- **If one of those keys removes files** or brings some back, those after it wait until
  that is done, so `j` starts from the rows that are left. The prompt row says so for as
  long as it takes, and `Esc` drops what waits. So does going to the pane, the other column
  or another project, which take your keys at once, and moving the cursor with the mouse.
  None of these stops the removal.
- **`Esc`** gives up and stays where you are. It drops the keys you typed since. If
  you [started spyc with commands](shell.md#command-line), and one of them
  asked for the folder, those after it are dropped too.
- **To ask for another folder,** press `Esc` first. Otherwise what you type waits, a `J` or
  a `:cd` too.
- **You can ask for the same folder again** after `Esc`. spyc asks the disk up to four times
  for one folder. After that, a new try waits for the newest of those questions. When 32
  such questions wait in all, spyc opens no other folder until one is answered, and says so.
  Agents can use 16 of them at most, so they never leave you with none.

This holds however you get there: `Enter`, `e`, `u`, `:cd`, `~`, `` ` ``, `gw`, `Space p`,
marks, `J` and its history, harpoon, `gf`, the `F` and worktree lists, another project, an
agent's `navigate_to` and the folder spyc starts in. That last one shows an empty list until
it opens. spyc says `This folder is empty` only of a folder it has read that holds nothing.

### In the second column, and from the pane

- **Column `b`** shows at once, blank, and fills once its folder has opened. If it can't be
  opened, or you press `Esc`, what was there before comes back.
- **`gf`, `gF` and a path opened from `^a u`** take the keyboard to the list. If no path is
  found, it goes back to the pane.
- **A folder an agent opens** takes no key from you. Until it opens, what you type at the
  list is for the rows you see, and `Esc` there gives it up. If you open a folder first, the
  agent is told to try again once yours has opened. A column `b` it opens doesn't take the
  keyboard from a folder you are opening in `a`.

### When the list changes under a prompt or a menu

- **A prompt is about what you saw as you opened it.** If the list goes to another folder
  while you type, `c`, `M`, `!`, `;`, `:`, `+` and the others still act on the files you had
  selected and in the folder you were in. `J` and `:cd` move the column you were in. A
  pattern to pick by, or a `:` command of your own in Lua, does nothing and says so.
- **A menu is for the entry it names.** If the list has changed under it, its next key only
  closes it, and spyc says so.
- **Your picks** are dropped once a copy, a move or a removal starts on them. Others stay.
  What one that failed or was refused left undone is picked again, unless you have picked
  other files or left the folder by then.

### Files that aren't on your Mac

macOS can keep a file in iCloud, or in a service like it, and leave only its name on your
Mac. The list shows a dim `⇣` right after such a name, as in `report.pdf⇣`. A directory
can be like that too. The mark never moves the list.

- **To open it downloads it.** So does anything else that reads it. `L` on the file says
  `(not on this Mac)`, and `:filetype` how much there is to download.
- **The mark goes** once the file is there: when you open it, or when the list next looks,
  as it does at `^L`.
- **Searches pass over it.** `:grep` and the agents' searches don't read such a file or go
  into such a directory. `F` lists the file, but doesn't go into the directory. If something
  was passed over, the search says so: `3 files not on this Mac weren't searched`.
- **The [tree that `L` shows](#see-sizes-and-details)** does go into such a directory. That
  fetches the names in it, but no file.
- **Git may download it.** The list shows no Git marker for such a file, so as not to
  download it. `gd`, and an agent's `git_status` or `git_diff`, read a file that may have
  changed, and so can download it.

A link to such a file has no mark. On Linux there are none. In a
[list on another host](pane.md#folders-on-a-host) that is a Mac, the mark says that the file isn't
on that Mac.

### When a file is slow to come

A file in iCloud that isn't on your Mac is downloaded when you open it. That can take
minutes, and nothing else waits for it. The prompt row says `downloading` with the file's
size, or `reading` for a file on a slow disk, and the file opens once it is all there.

- **`Esc`** gives up at once, and the file then stays closed. macOS may still finish the
  download.
- **What you type meanwhile** is for the file: `Enter` and then `G` goes to its end. An image
  takes no keys until it shows. If you go to the pane, the other column or another project
  first, the file stays closed.
- **`^s |`** leaves the list's keys to the list. The split opens once its file is there, and
  the same key on the same file gives up too. `^s f`, `^a +` and `^a l` work on the split
  before it opens. What you type after `^a l` waits for it.
- **`m`** in a table keeps the table until its text is there. A second `m` gives up.

This goes for `Enter`, `D`, `gF`, `^s |`, `m` in a table and the way back from your editor.
An archive says `reading` and leaves the list its keys, but `Esc` doesn't give it up: you go
into it once it is there.

### On a disk that stops answering

The markers and the branch stay as they were until it answers again. The panes, `Esc` and a
quit don't wait for it. An agent there that asks spyc for its context is answered after a
few seconds, without what is said of its own tab.

A session you restore with `spyc -r` or `spyc attach` waits on the screen, which names the
folders that haven't answered. It goes on by itself once they have.

- **`Esc`** or **`^C`** restores it without them. The other projects and tabs come back. A
  list there stays empty until its disk answers, then shows as you left it. A tab there comes
  back if its program still runs. Else it stays saved, unopened, and is never started later
  by itself.
- **`q`** gives the restore up, and the session stays saved.

It can't be detached or upgraded while it waits, since its projects aren't back yet.

**Starting spyc in a folder there** draws within a second, with the folder named and `Esc` to give
it up. Until the disk answers, spyc goes by its default settings. The project's own settings, the
colours and the startup tabs come once it does.

Your other projects don't wait for it. `Space j` lists a closed project
there too, with `no answer from its disk`. If you pick it, it opens once the disk answers, and
`Esc` gives it up.

### A folder that is removed

When the folder a column shows is removed, the column goes to `PROJECT_HOME`, or to the
nearest folder above that is still there. The prompt row says `directory not found, …`. The
same goes for a folder that a file has taken the place of, or a link that leads nowhere. If a
link to another folder has, the column shows what is in that one.

A folder that is removed and made again at once, as a build does with its output, stays on
screen, and what is made in it from then on shows by itself. If it is gone for more than
about half a second, the column has left it by then.

## Very large trees, on Linux

Linux gives each user a set number of folders to watch. So that other programs keep their
share, spyc watches only the top of a listing of more than 16,384 folders, or of more than an
eighth of what `fs.inotify.max_user_watches` allows. A note says so once.

What is on screen still refreshes, but a Git change far down isn't marked by itself. spyc
looks for such changes when you enter a folder or press `^L`, when an agent in the pane
stops working, and when something at the top of the listing changes.

## A window too small

Under 3 rows or 10 columns, spyc shows one line, `spyc: window too small`. The programs in
the pane run on and keep the size they had, and everything comes back when the window grows.

Until then, keys, pastes and the mouse do nothing, even with a pager or a menu open. Only
detaching works: `^d` or `Space d`, `^a Space d` from the pane, or a key you bound to it.
After a first `^d` the line says `^d again to detach`.
The first key of a pair, such as `g`, is forgotten when the window grows, and a drag that
was cut short copies nothing. A key bound to a Lua script starts nothing there, but a script
already running carries on.
