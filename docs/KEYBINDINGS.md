# spyc keybindings

Every key of the file list and the pane, the keys of the other views and the `:` commands. `?` in
the file list shows them inside spyc. For the few keys you'll use most, see the
[tour](TOUR.md#keybindings).

How to read a key:

- `^a` is Ctrl and `a`. `^a c` is `^a`, then `c`. After a `^`, a capital is the same key: `^F` is
  Ctrl and `f`, with no Shift.
- `gd` is `g`, then `d`. `5j` is a number, then a key.
- Press only the first key of several and wait a moment, and a popup lists most of what can follow.
  After `^a`, `^w` and `Space` it leaves out the keys that can do nothing just then, such as `^a t`
  outside an agy tab. They are all here.

Where a key works:

- **In the file list:** every key here, unless its section says otherwise.
- **In the pane:** only the keys that start with `^a` or `^w`, `^\`, `F10` and, except in a shell,
  `^z`. Every other key goes to the program, though in a Claude tab
  [`Esc` can differ](features/agents.md#claudes-vim-mode-and-esc). `^a k` takes you to the file
  list.
- **`Space` first:** the **leader**, for projects, worktrees and the session. In the pane, it is
  `^a Space`.

**The selection** is the files you picked, or the entry under the cursor when you picked none.
Other words are in the [glossary](GLOSSARY.md). To change a key, see
[the keymap](config/keymap.md). The [mouse](#mouse) works too.

## Keys of the view you are in

While the prompt row is idle, it shows a few keys of the view you are in: the file list, the
inventory, the graveyard, the pane or a pager beside them. It shows your own key where you
changed one, and leaves out a key that would do nothing just now. `?` starts with the same keys.

`:hints off` clears the row for this run, with spyc's other key hints, and
`[ui] menu_hints = "off"` does so for good. If the row has no room for `.`, the key that opens the
menu, the status bar shows `. menu` at its end until you first open one, or `^a . menu` from the
pane.

## Navigation

| Key | Action |
|-----|--------|
| `h` `j` `k` `l` / `←` `↓` `↑` `→` | Move left, down, up, right |
| `0`-`9` `<motion>` | Move that many times: `5j`, `10k`. Works with `h` `j` `k` `l` and the arrows |
| `gg` / `G` | Top / bottom of the column of names the cursor is in |
| `^B` / `PageUp` | Previous page |
| `^F` / `PageDown` | Next page |
| `:cd [<path>]` | Go to a directory. Alone, go to your home directory |
| `:cd <host>:[<path>]` | Show a folder [on another host](features/pane.md#folders-on-a-host), to look only. With no path, your home there |
| `:cd :<path>` | Go to a directory on this machine, from a list on a host. There a path without the colon [is the host's](features/pane.md#folders-on-a-host) |
| `Enter` | Open the directory or archive, or the file in the pager. An image fills the screen |
| `e` / `v` | Open the directory or archive, or the file in your editor (`$VISUAL`, then `$EDITOR`, then `vi`) |
| `V` | Open the file in your editor, above the pane |
| `D` | Open the file in the pager, above the pane |
| `u` / `-` | Go up to the parent directory |
| `Esc` | While a directory is slow to open, give up and stay where you are. While `:remote connect` or `c` in `Space h` connects to a host, give that up |
| `~` / `Home` | Go to your home directory. In a list on a host, your home there |
| `gw` | Go to the root of the column's worktree or repo |
| `J` | Go to a path you type, on the host if the list is on one. Type nothing, and `Enter` takes the newest path the pane printed. `<host>:<path>` shows a file [on another host](features/pane.md#files-on-a-host), or goes to a folder there |
| `/` | Search the names here as you type. Takes a glob, and `^` and `$` for the start and end |
| `n` / `N` | Next / previous match |
| `F` | Find a file by part of its name, anywhere in the repo, but for hidden files and what `.gitignore` names. `↑` / `↓` choose, and `Enter` goes to it. In a list on another host, [below the folder shown there](features/pane.md#find-a-file-on-a-host) |
| `:grep <pat>` | Search the text of the same files. Outside a repo, this and `F` search the project home |
| `.` | Menu for the entry under the cursor, each row with its key. The arrows move, `Enter` chooses and `Esc` closes. Any other key closes the menu and does its own work. It starts with the agents that claimed the entry, or something in it |

Half a page (`^d`, `^u`) is for the pager only. In the file list, `^d` twice [detaches](#detach).

## File operations

| Key | Action |
|-----|--------|
| `c` | Copy the selection; asks where, and again before it replaces files |
| `M` | Move or rename the selection; asks where, and again before it replaces files |
| `R` / `dd` | Remove the selection to the graveyard; asks first |
| `Ndd` | Remove `N` entries from the cursor down, picked or not: `4dd`. Asks first |
| `+` | Make a directory; asks its name |
| `O` | Make a file in your editor; asks its name |
| `L` | Long listing: name, permissions, size, time and more. On one directory, [the tree of sizes](#directory-tree) in it |
| `S` | Change the sort: name → size → mtime → ext |
| `:sort [name\|size\|mtime\|ext\|reverse]` | Sort by one of these, or turn the order around. Alone, say what it is |
| `:longlist` | The same as `L` |
| `:chmod` | Make the selection executable (`chmod +x`). It takes no mode |
| `:filetype` | Show what type the selection is |

When `c` or `M` asks where, `%` is each file's own name and `%%` a plain `%`. So `M`, then
`%.bak`, adds `.bak` to each name. `[delete] confirm = false` stops the question of `R` and `dd`.

The question before files are replaced takes a `y` only once you have typed nothing for half a
second. Until then `Enter` and the keys that move the cursor answer nothing. Any other key is a
no at once, and then does what it does in the list, unless it would remove or move something.
After the half second a no does nothing more, but `^d`, a count, the first key of any chord, such as
`^a`, `g` or `d`, and the keys that open a prompt, such as `:` and `!`, go on as in the list.

## Picks & inventory

You **pick** files in a directory to act on them all at once. The picks end when you leave it. The
**inventory** keeps copies of files until you put them somewhere, even in a later session.

| Key | Action |
|-----|--------|
| `t` | Pick or unpick |
| `T` | Pick by a glob you type |
| `^T` | Pick all, or none |
| `]p` / `[p` | Next / previous pick; goes round at the end |
| `yy` | Copy the selected files into the inventory. It takes no directories |
| `p` | Put the inventory's files here, or only the tagged ones, and take them out of it. Never replaces a file |
| `i` | Show or hide the inventory |
| `Y` | Take the file under the cursor out of the inventory |
| `z` | Empty the inventory into the graveyard, without asking |

These copy text to the clipboard:

| Key | Action |
|-----|--------|
| `yf` | The full path of the entry under the cursor, or of the picks. On another host, `<host>:<path>` |
| `yd` | The full path of the column's directory (in an archive, the path in it; on another host, `<host>:<path>`) |
| `yp` | What the pane shows |
| `yP` | The last prompt you typed |
| `ya` | The pane's scrollback, up to 10,000 lines |
| `:yank-lines N` | The pane's newest N lines, scrolled off or not |
| `:copy-answer` | The [last answer of the agent](features/agents.md#copy-an-agents-last-answer) in the tab, as it wrote it |

On Linux, copying needs `wl-copy`, `xclip` or `xsel`: see
[INSTALL.md](../INSTALL.md#clipboard-helper-linux-only). Over SSH it needs none, since the text
goes to your own terminal: see [`[clipboard]`](../CONFIGURATION.md#clipboard).

In the inventory (`i`):

| Key | Action |
|-----|--------|
| `t` / `Space` | Tag an item, or untag it |
| `p` | Put the tagged items here, or all when none is tagged |
| `x` / `d` | Remove an item, to the graveyard |
| `Enter` | Go to the directory it came from, and open it |
| `Esc` / `i` | Go back to the files |

## Graveyard (R-undo + soft-delete recovery)

What you remove with `R` or `dd`, or from the inventory, goes to the graveyard, with its
permissions and time. All your projects share the graveyard. When spyc starts and it holds more than
500 MB, spyc moves the oldest to your system's trash.

A worktree you delete with `W d` is **not** kept there: see [Worktrees](#worktrees). When an agent
removes one, [its uncommitted files are](features/agents.md#worktrees).

| Key | Action |
|-----|--------|
| `:undo` | Bring the newest thing in it back to where it was. Never replaces a file |
| `:graveyard` | Open the graveyard, newest first. For a key: `map KEY command graveyard` |
| `p` (in view) | Bring the entry back, here |
| `P` (in view) | Bring it back to where it was |
| `dd` / `x` (in view) | Move it to the system's trash |
| `Z` (in view) | Move everything to the system's trash; asks first |

`j`, `k`, `gg` and `G` move there, and `Esc` goes back to the files.

## Git views

These open in the pager, in colour. Changes within a line are marked too:
[`[diff] intraline`](../CONFIGURATION.md#diff--diff) says how finely.

| Key | Action |
|-----|--------|
| `gd` | The selection's changes since the last commit: staged, unstaged and new files |
| `gD` | The selection's staged changes, as `git diff --cached` |
| `gu` | The selection's changes since you staged, as `git diff`, and new files |
| `gm` | The selection's changes since the branch left the repo's base branch (`main`), committed or not |
| `gM` | The same for the whole branch, wherever the cursor is |
| `:diff [<base>]` | The same as `gM`, from a base you name: any branch, tag or commit |
| `gb` | Who last changed each line of the file (blame) |
| `gr` | On a struck-through row, which is a deleted file: get it back from git |
| `]g` / `[g` | Next / previous entry with changes; goes round at the end |
| `\|` (in view) | Old and new side by side, or in one column. Not in blame |

The base branch is the one `origin` uses by default, or `main` or `master` without one. If you
have both `main` and `origin/main`, changes count from the one your branch left more recently.

## Split pane

The pane is a terminal with a tab for each program. Its keys start with `^a`, and `^w` does the
same. With `[pane] ctrl_w_prefix = false`, `^w` goes to the pane's program while the pane has the
keyboard.

You can keep Ctrl down for the second key if it is a small letter. The exceptions are `^a ^a` and
`^w ^w`, which have uses of their own, and `^a i`, since many terminals send `^i` as `Tab`. Before
`[`, let Ctrl go: many terminals send `^[` as `Esc`, and `^a Esc` can interrupt an agent.

`agy` is Antigravity's program, and zot is another agent that spyc knows.

### Tabs

| Key | Action |
|-----|--------|
| `^a c` | New tab: asks for the command, and starts in the project home. With [a folder on a host](features/pane.md#a-new-tab-from-a-folder-on-a-host) in the list, it opens there, in that folder |
| `^a C` | New tab: asks for the command, then the directory. On a host the path is the host's, and `:~/src` is one of this machine. `buildbox:~/src` is on that host, from any list |
| `F9` | (from the file list) New tab with `claude --resume`, on the host when the list shows a folder there |
| `^a n` / `^a ]` | Next tab |
| `^a p` / `^a [` | Previous tab |
| `^a 1`..`9` | Go to tab N |
| `^a ^a` | Go to the tab you were in last |
| `^a r` | Rename the tab |
| `^a K` / `^a x` | Close the tab and end its program. Asks first while the program runs, or may run (its mark is `?`). If the tab has gone by the time you answer, no other one closes |
| `^a R` | Restart the tab's program in place. An agent goes on with its conversation, if spyc knows it. One that a script starts begins afresh, except Claude. Asks first while the program runs, or if starting the tab may send a prompt again |
| `^a F` | Fork the tab: claude and codex go on with a copy of the conversation in a new tab. A shell opens again in the same directory. agy and zot can't, nor an agent that a script starts |
| `^z` | Suspend the tab's program (💤), or go on. In a shell, `^z` is the shell's |
| `^a .` | Menu for the tab, with why its agent needs you. Works as `.` does |
| `^a !` | Go to the agent that needs you, in any project (as `Space !`) |
| `:tab-order [N]` | Move the tab to place N. Alone, show the order. To move it one place, give `pane_tab_move_left` and `pane_tab_move_right` [keys of your own](config/keymap.md#action-names) |
| `:pane-info` | What the tab runs, with versions: the command, its jar and the process in front now |
| `:start-held` | Start this project's held tabs; asks first. A tab is held when you restored [a copy of another machine's session](features/projects.md#a-session-saved-on-another-machine), or when starting it would [send its prompt again](features/projects.md#tabs-that-were-given-a-prompt). It starts [tabs that came back ended](features/projects.md#start-the-tabs-that-a-restore-left) too |

### Keyboard, size and columns

| Key | Action |
|-----|--------|
| `^\` / `F10` / `^a \` | Hide the pane, or show it again. To open the first tab, use `^a c` |
| `^a j` / `^a k` | Give the keyboard to the pane / the file list |
| `^a a` / `^a h` | From the right column, go to the left one (`a`), or back to the pane if you came from there |
| `^a b` / `^a l` | Go to the right column (`b`). From the pane, only when that column is as tall as the screen |
| `^a z` | Zoom: give what has the keyboard the whole screen, and back |
| `^a +` / `^a -` | Make the pane taller / shorter. With two columns and the keyboard in one of them, make the right one wider / narrower |
| `^a d` | Dim what doesn't have the keyboard, or stop dimming it. At the start, it is on |
| `^s \|` / `^a \|` | Show the file under the cursor in a second column, kept up to date as it changes. Press it on another file to show that one, or on the same file to close the column. Refused while a second file list is open: `^s x` closes that |
| `^s r` | Open what you closed last in the second column again, as it was: a preview or a second file list. Refused while that column is open |
| `^s f` / `^a f` | Make the second column as tall as the screen, or only as the file list |
| `^s n` | Open a second file list, column `b`, at `PROJECT_HOME` |
| `^s x` | Close the second file list. `^s r` opens it again. If you quit instead, `spyc -r` brings it back |

The `^s` keys work from the file list. In the pane, use `^a |` and `^a f`. `^s r`, `^s n` and
`^s x` have no such key, `^a r` renames the tab and `^a x` closes it: press `^a k` first. `^a X`, `^a =` and `^a _` do the same
as `^a x`, `^a +` and `^a -`. While something is zoomed, spyc refuses `^a j`, `^a k` and a change
of the pane's height.

### Send to the program

| Key | Action |
|-----|--------|
| `^a s` | The selection's paths, relative to the program's directory if they are in it. A directory ends in `/`. For a tab on another host, the paths there, by its `map`. [A file on a host](features/pane.md#send-the-path-of-a-file-on-a-host) goes as `host:/path`. [Nothing is sent](features/pane.md#when-an-agent-asks-you-something) while an agent asks you something |
| `^a P` | The text in the selected files, but not in those of a list on a host |
| `^a i` | The text in the inventory's tagged files, or in all of them |
| `^a >` | Send the lines spyc holds. It holds what you paste into a shell that [would run each line at once](features/pane.md#paste-lines-into-a-shell). Later pastes then go straight in |
| `^a Del` | Throw those lines away, with what you typed after them (Delete or Backspace) |
| `^v` | (in an agent's tab) The agent's own key to paste an image. In a tab on another host, spyc [sends the image there](features/pane.md#paste-an-image-to-an-agent-on-a-host), and `Esc` gives that up |
| `Ctrl+J` | A new line, for a message of several lines |
| `^a ↓` | A plain `^a` |
| `^w ^w` / `^w ↓` | A plain `^w`, which deletes a word in a shell or an agent |
| `^a Esc` | A plain `Esc`. It interrupts a working Claude, even when spyc [holds `Esc` back](features/agents.md#claudes-vim-mode-and-esc) |
| `Shift-Esc` | The same in a Claude tab, in a terminal that reports Shift |

### Read what it printed

| Key | Action |
|-----|--------|
| `^a v` | Scroll back, search and copy, in [the pager](#pager) |
| `Shift-PgUp` | The same, a page above the end, unless the program uses the key: see [the pane](features/pane.md#scroll-back-through-a-tab). `Shift-PgDn` pages down there |
| `^a u` | Quick Select: a letter on each URL, path, SHA and IP address. The small letter copies, the capital opens, `Ctrl` with the letter types it into the tab and `Esc` leaves |
| `gf` | (from the file list) Go to the file whose path the pane printed last. In a tab on another host, show it in the pager |
| `gF` | (from the file list) Open that file, at the line it names |
| `^a t` | An `agy` tab's thinking, in the pager (`r` reads it again) |
| `^a g` / `:images` | (`:images` from the file list) The images the agent received, and those you pasted and haven't sent (`j`/`k` and `g`/`G` move, `Enter` opens, `q` closes) |

## Pager

The pager shows files, and the output of commands and git. `H` or `F1` lists its keys. In a
list, such as `Space h` or `W l`, it explains the list's columns and keys first, and `H` again
lists the pager's.

| Key | Action |
| --- | --- |
| `j` / `k` | A line down / up |
| `^d` / `^u` | Half a page down / up |
| `Space` / `b` | A page down / up |
| `g` / `G` | Top / bottom |
| `:N` | Go to line N |
| `/` / `?` | Search forward / backward |
| `n` / `N` | Next / previous match |
| `y` / `Y` | Copy all of it: the source / as shown |
| `V` | Select lines: move to the first line, press `V` again, move to the last, `y` copies |
| `^v` | Select a block: move to a corner, press `^v` again (or `V` for lines), move, `y` copies |
| `m` | Markdown or JSON: formatted, or its source. CSV or TSV: a [table](#csv-table), or the file as written |
| `l` / `w` / `W` / `f` | Line numbers / spaces and tabs shown / long lines wrapped / full width: on or off |
| `v` / `p` | Open the file in your editor / in `$PAGER` |
| `s` | Save output to a file |
| `q` / `Q` / `Esc` | Close |

The arrows, `PageUp`, `PageDown`, `^b`, `^f`, `Home` and `End` move too. While you select, `h`, `l`,
`w`, `b`, `0` and `$` move along the line, and `Esc` gives up.

`Enter` on a **PNG, JPEG, GIF or WebP** file shows the picture on the whole screen, if your
terminal can show pictures. If not, a message says so. spyc goes by what is in the file, not by
the end of its name. In a Markdown file, `i` shows the Mermaid diagram in view as a picture, and
`o` opens it in your system's viewer.

While a picture fills the screen:

| Key | Action |
| --- | --- |
| `s` | Save a copy (for an image file, says where it is) |
| `y` | Copy the image to the clipboard |
| `Y` | Copy the file's path (for a diagram, its Mermaid source) |
| `b` | Show the image as base64 text |
| `o` | Open in your system's image viewer |
| `c` | Light or dark (Mermaid diagrams only) |
| `q` / `Esc` / `i` | Close |

For a picture [on another host](features/pane.md#files-on-a-host), `s` saves a copy here, `Y`
copies `<host>:<path>` and `o` is refused.

The pager can also open in part of the screen:

- **`D`** opens the file above the pane, which stays in sight.
- **`^a v`** opens the pane's scrollback in the pane, as it was when you pressed it.
  `[pager] scrollback_line_numbers` turns its line numbers on. A codex or agy tab shows the
  agent's transcript instead, and so does a claude tab with nothing to scroll back to. `T` changes
  between the two, `t` shows or hides tool calls, `c` hides or shows the times and `r` reads it
  again. [`claude_transcript_scrollback`](../CONFIGURATION.md#spycrctoml-at-a-glance) and
  `agy_transcript_scrollback` say which one comes first.
- **`^a t`** opens an `agy` tab's thinking in the pane: each prompt, then the reasoning for it.

In the last two, `Esc` goes back to the program, and so does scrolling down past the end.

### CSV table

A `.csv` or `.tsv` file opens as a table:

| Key | Action |
| --- | --- |
| `j` / `k` | A row down / up. The page keys, `g`, `G` and `:N` go by rows too |
| `h` / `l` (`←` / `→`) | Previous / next column |
| `0` / `$` | First / last column |
| `/` / `?`, `n` / `N` | Find a cell, or a column by its name. While it says `searching…`, any key ends the search |
| `Enter` | The row on its side, one field on each line, and back. There, `j` / `k` go by field and `h` / `l` by row |
| `y` / `Y` | Copy the cell / the row as the file has it |
| `m` | The file as written, and back |

### Diff

In a diff or a commit:

| Key | Action |
| --- | --- |
| `[[` / `]]` | Previous / next file |
| `[c` / `]c` | Previous / next hunk |
| `za` | Fold the file you are reading to its first line, or open it again |
| `zM` / `zR` | Fold every file / open them all |
| `\|` | Old and new side by side, or in one column |

`O`, `Tab`, `<` and `>` are for the list of files and hunks beside it, with the keys of
[the outline](#markdown-outline) below.

### Markdown outline

In a formatted Markdown file (`m` changes to it from the source):

| Key | Action |
| --- | --- |
| `za` | Fold or unfold the section you are reading: the one the outline marks, or with no outline beside the text the nearest heading at or above the top of the view. With none there, as under front matter, the first folded section in view, or else the first one |
| `zM` | Fold every section |
| `zR` | Unfold everything |
| `[[` / `]]` | Previous / next heading |
| `O` | Show or hide the outline, the list of headings beside the text, in every pager until you quit spyc |
| `Tab` | Move the keyboard to the outline, or back to the text |
| `<` / `>` | Make the outline narrower / wider, as dragging its edge does |

While the keyboard is in the outline:

| Key | Action |
| --- | --- |
| `j` / `k` (`↓` / `↑`) | Next / previous heading. The text follows at once |
| `g` / `G` (`Home` / `End`) | First / last heading |
| `Enter` | Read there: what hides it unfolds, and the keyboard is back in the text |
| `Esc` / `q` | Close the pager, as anywhere in it |

Any other key does what it does in the text.

A folded heading is marked `▸ N lines`. The smaller headings under it fold with it.

### Directory tree

`L` on one directory shows the sizes in it, two levels deep:

| Key | Action |
| --- | --- |
| `zr` / `zm` | Open one more level / close the deepest open one |
| `zR` / `zM` | Open every level / only the first |
| `za` | Open or close the directory at the top of the view |

## Shell

| Key | Action |
|-----|--------|
| `!` | Run a command and show its output in the pager |
| `!!` | Run the last `!` command again, on what is selected now |
| `!?` | The history of your commands: search it, or edit one and run it |
| `;` | Run a program that needs the screen, such as `htop` or `vim`, above the pane |
| `$` | Open your `$SHELL` |
| `Space m` | The make menu: the targets of the Makefile under the cursor, or in this directory. Type to filter them, and choose one to run it as `!` does |
| `:make [target…]` | Run Makefile targets from this directory, each word its own argument (`:make check V=1`). Alone, open the make menu |
| `:exec` | Run the program under the cursor and show its output in the pager |
| `:setenv [-p] NAME=VALUE` / `:unsetenv NAME` | Set an environment variable for this project, or take one back. `-p` keeps it, as plain text, so not for a secret |
| `:remote connect <host>` | Connect to a remote host, and put this spyc there if it isn't. A message says how it went |
| `:remote disconnect <host>` | End the connection. The tabs there stay and their programs run on. Asks first when that cuts a tab off, or when it is a production host |
| `:remote add <host> [ssh alias]` / `:remote remove <host>` | Put a host on this project's list, or take it off. With an alias, a host your configuration doesn't name; `Tab` completes the alias from your ssh configuration. `user@address` alone names the host after its address |
| `:remote production <host> [off]` | Mark a host you added as a [production host](features/pane.md#production-hosts), or clear the mark |
| `:remote list` | This project's remote hosts and the others, as `Space h` shows them |
| `:tab @<host> [command]` | Open a tab whose program runs on that host, in your home directory there. Without a command, your shell |
| `:tab [command]` | With a folder on a host in the list: open a tab there, in that folder |
| `:` | Type one of spyc's own commands. They are in the tables of this page |

`%` in a `!` or `;` command is the selection, relative to the directory the command runs in, so
`./%` runs the script you selected. A file elsewhere gets its full path. `%%` is a plain `%`:
`!printf '%%s\n' %` prints each selected name. For more, see
[Shell and the command line](features/shell.md).

`Tab` completes a path at the end of a `!`, `;`, `:!` or `:;` line. It escapes spaces and special
characters as a shell does (`q3\ notes.txt`, `50%%.txt`). It also completes the names of `:`
commands, and `Tab` again goes to the next match.

While a `!` command runs in the pager, it gets every key but these:

| Key | Action |
|-----|--------|
| `^C` | Interrupt it, as `^C` in a terminal does. If it is still starting, it never runs |
| `^\` | Kill it, its shell and its jobs |
| `^Z` | Send it to the background. `:fg` brings it back |

## Background tasks & buffer history

A `!` command that takes long can go on in the background. The pager also remembers the last ten
views you closed.

| Key | Action |
|-----|--------|
| `^Z` | (in the `!` pager) Send the command to the background |
| `:fg` / `:fg N` | Bring back the newest task / task N. One that ended shows its output and leaves the list. One marked `detached` opens in the task viewer and stays |
| `gB` / `:task N` | Look at the newest task / task N without bringing it back: the task viewer |
| `[t` / `]t` | (in the pager) Previous / next task in the viewer |
| `S` / `C` | (in the task viewer) Pause / continue the task |
| `:pause [N]` / `:resume [N]` | Pause / continue the newest task, or task N |
| `:task-drop [N]` | Take a task off the list: one that ended, or one marked `detached`, which spyc lost touch with. That one's program runs on. To get in touch with it again, use `:resume` or `C` |
| `:task-to-pane [N]` | Move a running task to a new pane tab |
| `:pane-to-task [N]` | Move the active tab, or tab N, to the background tasks |
| `gp` | Open the view you closed last |
| `:bprev` / `:bnext` | Previous / next view you closed. `:bnext` needs an open pager, where `:` goes to a line, so use `]b` there |
| `[b` / `]b` | (in the pager) The same |

A task shows on the pane's divider with its number:

| Mark | The task |
|---|---|
| `[N+]` | runs, and has new output |
| `[N●]` | runs, with nothing new |
| `[N⏸]` | is paused |
| `[N✓]` | ended well (exit 0) |
| `[N✗]` | failed, crashed or was killed |
| `[N?]` | is gone, and spyc can't tell how it ended |

When you close the viewer of a task that ended, the task leaves the list. `[b` can bring its
output back later.

## Marks & filters

| Key | Action |
|-----|--------|
| `m{a-z}` | Mark this place with a letter, also [on a host](features/pane.md#folders-on-a-host) |
| `'{a-z}` | Go to a mark. One on a host connects it if need be |
| `''` | Go back to the directory you were in before |
| `:marks` | List the marks |
| `` ` `` | Go to the start directory (set it with `gS` or `:startdir`) |
| `a` | Show or hide dotfiles |
| `o` | Show or hide what builds make, such as `target` and `*.o` |
| `=` | Show only what matches: part of a name, a glob (`=*.rs`), the start of a name (`=^2026`), your picks (`=!`), git's changes (`=git`) or harpoon (`=h`). Empty shows all again |
| `:limit <what>` | The same as `=`: `:limit *.rs`, `:limit git` |

[`[[ignore_masks]]`](../CONFIGURATION.md#ignore-masks--ignore_masks) changes what `a` and `o`
hide.

## Harpoon (per-worktree pinned files)

A list of up to nine files and directories you go back to often
([more](features/browsing.md#harpoon--pinned-working-set)). Each worktree has its own, so a second
column in another worktree has another list. Outside a repo, the list is the project home's.

| Key | Action |
|-----|--------|
| `Ha` | Add the entry under the cursor |
| `Hx` | Take it out |
| `H1`..`H9` | Go to entry N: open a directory, or put the cursor on a file |
| `Hh` | Show the list (`j`/`k` move, `K`/`J` change the order, `dd` takes one out) |
| `=h` | Show only these entries, and the directories that lead to them |

## Project home & session

A project has a home directory, `PROJECT_HOME`: at first the one you opened it in. The session
is all your open projects, and has a name such as `SAFFRON_CUMIN`. Both show on the status bar,
and `spyc -r` brings them back.

In the pane, press `^a` before `Space`: `^a Space p`. Press `Space` alone and wait, and a popup
lists its keys.

### Projects

| Key | Action |
|-----|--------|
| `Space n` | Open a directory as a project, and go to it |
| `Space x` | Close this project, but not the last one. Asks first while a tab or an editor in it runs, or may run (a tab marked `?`) |
| `Space j` | List the open projects and the last few you closed (`j`/`k` and `Enter`, or `1`-`9`; `K`/`J` change the order, `/` searches, `H` explains the list, `q` closes) |
| `Space Space` | Go to the project you were in last |
| `Space 1`..`Space 9` | Go to project N |
| `Space ]` / `Space [` | Next / previous project; goes round at the end |
| `Space !` / `^a !` | Go to the agent that needs you, in any project: first the one that waits longest, then one that failed, then one that finished and you haven't seen. Again, for the next |
| `Space b` | The agent board: every agent, and what it needs from you (`j`/`k` and `Enter` go to one, `u` shows all it has posted, on a [thread](features/projects.md#read-a-whole-result) `Enter` opens it and `x` takes it off the project's board and `+` lets more answers come once it stopped at six, `s` marks its finished turn seen, `<` puts it off until its state changes, `/` searches, `H` explains the board, `q` closes) |
| `Space h` | The remote hosts with their addresses, this project's first (`j`/`k` move, `Enter` lists what runs there and opens it, `t` opens a shell tab there, `c` connects, `D` disconnects, `a` adds a host, `P` marks a production host, `x` takes one off the list, `/` searches, `H` explains the list, `q` closes) |
| `:order [N]` | Move this project to place N. Alone, show the order |

### Project home

| Key | Action |
|-----|--------|
| `Space p` | Go to `PROJECT_HOME` |
| `gP` / `Space P` | Make this directory `PROJECT_HOME` |
| `gS` | Make this directory the start directory, where `` ` `` goes |
| `:project [.\|<path>\|clear\|config\|name [NEW]]` | Set or clear `PROJECT_HOME`. `config` opens the project's own settings, and `name` shows or changes its name |
| `:startdir [.\|<path>]` | Set the start directory |

Both begin as the directory you opened the project in. `PROJECT_HOME` is where new tabs start. The
start directory is only where `` ` `` goes, and where tabs start if you cleared `PROJECT_HOME`.
[`[pane] new_tab_cwd`](../CONFIGURATION.md#spycrctoml-at-a-glance) can change that to the root of
the worktree you are in, or the directory you are in.

### Worktrees

A worktree is another checkout of the same repo.

| Key | Action |
|-----|--------|
| `Space w l` / `W l` | List them, to go to one |
| `Space w n` / `W n` | Make one |
| `Space w d` / `W d` | Delete the one you are in; asks first. The files of the repo's main checkout then show. Refused if it has changes, commits that are on no branch or not pushed from a submodule, or something spyc can't look at, if an agent claimed it or while the other column is in it |

**Deleting one also deletes the files in it that Git ignores, such as `.env`, for good.** Copy out
what you need first. The branch and its commits stay.

The `W` keys work in the file list only.

### Session

| Key | Action |
|-----|--------|
| `Q` / `ZZ` / `:q` / `:quit` | [Quit](#quit) |
| `^d` twice / `Space d` / `:detach` | [Detach](#detach): spyc runs on, and `spyc attach` comes back |
| `Space s` / `I` | About this session: its process, memory and number of files |
| `:name <NEW>` | Rename the session. Refused if another one, running or saved, has the name |
| `:whoami` | Show `user@host` |
| `:attach` | List the other running sessions, with their projects |
| `:attach project NAME` | Bring session NAME's projects here, their tabs running on. That session ends. If another terminal has it, spyc asks first, and only `y` brings it |
| `:attach tab NAME` | Bring session NAME's tabs into this project. That session ends. Asks as above |
| `:detach project [NAME]` | Move this project, or the one you name, into a session of its own, its tabs running on. `spyc attach` with the name spyc shows goes there |
| `:detach tab [N]` | Move the active tab, or tab N, into a session of its own, its program running on. The project stays |
| `:upgrade` | Move the session to the spyc installed since this one started, its tabs running on. Asks first if that one is older, or if something would be lost, as `^d` does |
| `?` / `F1` / `Space ?` | Every key |
| `Space a` / `:about` | About spyc |
| `gV` / `:version` | The version |
| `q` | Does nothing in the file list, and says so: a later spyc may record macros with it. To quit, use `Q` |

### Quit

`Q`, `ZZ` and `:q` save the session. They end its tabs, background tasks and the `!` command that
runs. After the first `Q` or `ZZ`, a message says what quitting would cut short, and the same keys
again within two seconds quit. `:q` quits at once, but asks `[y/N]` if it would cut one of these
short:

- a tab or task that runs, or may run (a tab marked `?`);
- lines that spyc holds for a shell (`^a >`);
- an open editor;
- a copy or other work on files;
- a Lua script;
- changes to an archive that aren't written.

If `^d` would keep them running, the question says so.

### Detach

The first `^d` in the file list says what detaching does, and a second one within two seconds
detaches. `Space d` and `:detach` need no second press. A single key that you bound to
`detach` asks as `^d` does.

In the pane, `^d` goes to the program, so press `^a Space d`. From another terminal,
`spyc attach -d` takes the session from this one.

- **The first detach** after `spyc` or `spyc -r` asks before it loses anything, on one `^d`: archive
  changes that aren't written, input a program hasn't read, lines held for a shell (`^a >`) or a
  copy that isn't finished. While an editor is open, it refuses. After you attach again, a later
  `^d` loses none of this and doesn't ask.
- **If a tab is still starting,** `^d` waits for it, then detaches if you did nothing meanwhile.
  `Esc` or `^c` stops the wait.
- **If a program is still reading a long paste** after you answer yes, `^d` waits for it, up to 40
  seconds. `^c`, `Esc` or any other key keeps you in spyc, and the paste isn't lost.

[When `^d` refuses](features/projects.md#when-d-refuses) has the rest.

## Display & config

| Key | Action |
|-----|--------|
| `C` | Colours on or off |
| `^L` | Draw the screen again, and look for new files and git changes |
| `^R` | Read your settings again. spyc also does so when you save them |
| `Esc` (×2) | Leave a prompt. In `!`, `:` and others where you edit a line, the first `Esc` changes to vi's keys for editing it, and the second leaves. In `/`, `=` or most questions, one is enough. `^C` leaves a line you type at once. A few questions want `y` or `n`, and say so |
| `:activity` | Show or hide the activity monitor: how often spyc draws, its memory and the agents' calls. `transparent` / `solid`: how it looks. `dump`: why each tab has its dot, and each agent's connection |
| `:archive` | Open archives: `info` / `list` / `write` / `discard` / `unmount` / `cancel`. `Enter` on an archive opens it |
| `:agent` | `list` / `registry`: the agent tabs, and the files agents claimed. `hud off\|compact\|full\|info\|dump`: the agent strip |
| `:why-status` / `:why-git` | Why the active tab has its dot / where each column's git marks come from |
| `:dump-scrollback` | Write the active tab's scrollback to `spyc-scrollback.txt` in the state directory |
| `:set KEY=VALUE` | Change a setting for this run: `sort` (as `:sort`, but not `reverse`), or `flags`, how the status bar shows [what is out of the ordinary](../CONFIGURATION.md#status-bar-state--layout-status_flags): `auto`, `short` or `full` |
| `:hooks` | How each agent is connected to spyc: `on` / `on!` / `off` / `ask` `[agent]`. Alone, list your answers |
| `:hints` | When you choose a menu row, a message names its key, until you have used that key three times. This lists the keys it no longer names. `reset` brings them back. `off` hides all key hints for this run, and `on` undoes that |
| `:startup-tabs` | Where the tabs at launch come from. `forget` asks again about a repo's list |
| `:skill` | The guide for agents: `status` / `update` / `update replace [agent]` (your own copy too) / `remove` / `ask` |
| `:lua` | Scripts: `status` / `on` / `off` / `reload` |
| `:stderr` | spyc's own error log for this run. The status bar's `⚠N` counts the lines you haven't seen, and a click on it opens this |
| `:events` / `:log` | The last 5,000 messages of this session, newest last, with their time, project and tab. It leaves out progress and hints. Kept across crashes, `^d` and `:upgrade` |
| `:board` | All that agents posted on this project's [board](features/projects.md#the-projects-board), newest first. `clear` takes every post off it, once you say `y` |
| `:prompt` | `:prompt <name>` types one of your `[prompts]` into the active tab. Alone, list them |
| `:notify test` | Try every way spyc can notify you |
| `:date` | The date and time, in UTC |

## Mouse

The mouse is on. The wheel scrolls what is under the pointer, whichever part has the keyboard.
For more, see [Mouse](features/mouse.md).

### Click

| Gesture | Action |
|-----|--------|
| Left click | Give that part the keyboard. A program that uses the mouse gets the click too |
| Left click on a file row | Move the cursor there. To copy names, [drag](#drag) |
| `Ctrl` + left click (pane) | Only gives the pane the keyboard; the program doesn't get the click: see [Ctrl+drag](config/mouse.md#ctrldrag) |
| Left click on a pane tab | Go to that tab |
| Left click on a project's name (status bar) | Go to that project, as `Space N` does. On the count (`2/4`), list the projects, as `Space j` does |
| Left click on a folder in the status bar's path | Go up to it, as `u` does |
| Left click on the status bar's agent | Give the pane the keyboard |
| Left click on the background tasks' tags (divider), or `bg:` (status bar) | Open the task viewer, as `gB` does |
| Left click on a question's `y` or `n` (`[y/N]`, or `[y]` and `[n]`) | Answer it, as the key does |
| Left click beside a centred pager | Close it, as `q` does |
| Left click on a row's `=` or `#` | List the agents that claimed it, or something in it. `j` / `k` or the arrows move, `Enter` or a click goes to the agent's tab and `Esc` closes |
| Left click on a menu row | Do what its key does. A row for several keys (`1-9`) names them |
| Any click outside an open menu | Close the menu, and nothing else |
| Double click on a file row | Open it, as `Enter` does |
| Double click on the session's name (status bar) | Rename the session: the `:` line opens with `name` and that name. One click does nothing |
| Double click on the status bar, the divider or the prompt row | Copy the whole line, such as an error. On a tab, a project's name or a tag, each click does its own action instead |
| Double click on the agent strip | Show where its figures come from |
| Middle click | Paste the clipboard |

### Drag

| Gesture | Action |
|-----|--------|
| Left drag | Select text, and copy it when you let go. In the file list, copy the names of the rows you drag over |
| `Ctrl` + left drag (list) | Copy full paths instead of names |
| `Ctrl` + left drag (pane) | Select in a program that uses the mouse itself. The pane holds still until you let go. Your terminal must pass it on: see [Selecting text](config/mouse.md#selecting-text) |
| Drag a project's name along the status bar | Move that project, as `:order` does |
| Drag a tab's label along the divider | Move that tab, as `:tab-order` does |
| `Shift` + drag | Your terminal's own selection, without spyc (Option or Fn in iTerm2) |

### Right click

iTerm2 keeps a plain right click for its own menu, so hold Ctrl there
([other terminals](config/mouse.md#which-right-click-reaches-spyc)). With the keyboard, `.` and
`^a .` open the menus of the entry and of the active tab.

| Right click on | Opens |
|-----|--------|
| A file row | Its menu, as `.` does, with the cursor moved there |
| The pane, while its program runs | The active tab's menu, as `^a .` does, with the keyboard in the pane |
| A pane tab | That tab's menu, and goes to the tab |
| The pane divider, off the tabs | The `pane tabs` menu: new, next and previous tab, zoom, grow, shrink. The keyboard goes to the pane |
| The background tasks' tags, or `bg:` | The `tasks` menu: the task viewer, and each task to bring back (`:fg N`) |
| The split's divider | The `split` menu: height, go to a column, dim, close |
| The agent strip | The `agent strip` menu: its size, and where its figures come from |
| A project's name (status bar) | Goes to it, and opens its menu: close, its home, make this its home, list, open, next, previous and the agent that needs you |
| The count of projects | The rows for all projects |
| The status bar's git part | List worktrees, make one, delete this one if it is clean, `gd` and `gM` |
| The status bar's agent | The active tab's menu, as `^a .` |
| The status bar's session | Its info, and rename |
| An open pager | Its menu: save and close. For a running `!` command, background, interrupt and kill. For a task, bring back, pause or continue, interrupt, move to a tab, next and previous |
| Anywhere else, with no question or full-screen view open | The leader menu |

### The wheel

| Over | What it does |
|-----|--------|
| The file list | Moves the cursor |
| The pager | Scrolls the text |
| The pane | A program that uses the mouse gets the wheel. codex scrolls its `^T` transcript, and a shell opens spyc's scrollback. See [Mouse](features/mouse.md#scroll) |

### Turn the mouse off

While the mouse is on, your terminal can't select text on its own.

| Command | Does |
|-----|--------|
| `:mouse on` / `off` | Turn the mouse on or off for this run, even if spyc reads your settings again |
| `:mouse auto` | Do as your settings say again |
| `:mouse` | Say whether the mouse is on |

For good, set `capture = false` under `[mouse]`. To copy with no mouse, use `^a u` in the pane or
`y` in the pager. The other settings are `scroll_lines`, `pane_scroll_lines`, `pane_scroll_view`
and `invert_scroll`: see [the mouse settings](config/mouse.md).
