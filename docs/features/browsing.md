# Browsing files

Part of spyc's [feature reference](../../FEATURES.md). The file list and what acts on it: browsing, selection, file operations and their safety net, and the ways back to a place.

## Directory browsing

- **Enter** descend into a directory, or view a text file in the pager —
  or, on a PNG / JPEG / GIF / WebP, show the picture full-screen (`s` save,
  `y` copy image, `Y` copy path, `b` base64, `o` external viewer, `q`
  dismiss). A photo taken with the phone or camera on its side shows, and
  copies, the right way up. Detected by magic bytes, so an extensionless
  screenshot still previews and a misnamed `.png` full of text opens as the text
  it is. Needs a terminal with a graphics protocol; without one, `o` still opens
  it.
- **e / v** descend into a directory, or open a file in `$EDITOR` (suspends TUI)
- **dd / Ndd** remove the cursor entry (+ N-1 below) to the graveyard,
  confirming with `y` (bare `d` arms the chord, vim-style; any other key
  cancels). If what they would remove changes after the first `d`, nothing is
  removed
- **V** open `$EDITOR` in the top pane — bottom pane stays visible.
  Focus nav still works while it's open: `^a-j`/`^a-k` to/from the bottom
  pane, `^a-h`/`^a-l` between split columns (same workflow as `D` below);
  other pane commands (new/close/rename tab, send, …) stay paused while
  editing — quit the editor to use them
- **D** open the cursor file in spyc's in-app pager mounted in the
  top-pane slot — bottom pane stays visible. Same loader as `Enter`
  (syntax highlighting, markdown render, hex dump for
  binaries, truncation banner for big files) but mounted in the
  top slot instead of as a centred overlay. Workflow: `D` on a
  doc, `^a-j` into the bottom pane to do work, `^a-k` back to
  scroll the doc. Files past 5 MB fall back to `$PAGER` as a top
  overlay (streaming from disk wins for multi-GB logs)
- **u / -** climb to the parent directory (cursor returns to the dir you came from)
- **A window too small to lay out**, under 3 rows or 10 columns, shows one
  line, `spyc: window too small`, and nothing else until it grows again.
  Keys, pastes, clicks, the wheel and drags do nothing there but detach
  (`^d` or `Space d`, `^a Space d` from the pane, or a key you bound to
  detach), even with a pager, a menu or an overlay open. A chord begun there
  ends when the window grows back, and a drag the squeeze cut short copies
  nothing. A key bound to a Lua script starts nothing there; a script already
  running carries on. The panes keep the
  size they had and their programs keep running, and the frame comes back
  whole.
- **The cursor stays on its file** when the listing changes under it: a file
  an agent writes above it, one deleted, a new `:sort`. Once its own file has
  gone, it stays on its row.
- **~ / Home** jump to home (`H` is the harpoon prefix — see Harpoon)
- **J** jump to any path (with `~` and `$VAR` expansion, frecency-ranked
  suggestions from visit history). With nothing typed it offers the
  newest path the active pane printed — the one `gf` would find — dimmed
  in the prompt: `Enter` goes there (a file opens its directory with the
  cursor on it), `→`/`End` loads it for editing, and typing replaces it.
  The prompt opens at once even when a suggestion sits on a mount that's
  stopped answering. In a codex pane the agent's own input box isn't read
  as output; see [output navigation](../HARNESS.md#output-navigation).
- **F** project-wide fuzzy filename finder. Walks the focused
  commander's worktree root (its repo root, else `PROJECT_HOME`,
  else the current dir) honouring `.gitignore`, and ranks what
  you type fzf-style, a basename hit above a parent-directory hit.
  Up/Down move selection, Enter chdirs to the matched file's parent
  and places the cursor on it; Esc cancels. There's no index to
  build: it walks the tree when you open it.
- Multi-column layout that adapts to terminal width
- Colour-coded entries: directories, executables, symlinks, files
- **Git status markers** — two-character left-gutter pair whose *positions*
  mirror `git status -s`: column 0 = staged side, column 1 = unstaged side.
  The glyphs are spyc's own, not git's letters: `~` modified, `+` added,
  `-` deleted, `>` renamed, `!` conflicted, `?` untracked. So `~ ` is
  ready-to-commit, ` ~` working-tree-only, `~~` partially staged with
  further edits, `>~` a staged rename with unstaged tweaks, ` ?` untracked
  (the leading space keeps `?` in the unstaged column), and `!!` conflicted
  — a conflict sets both halves. Each char is coloured independently
  (modified=amber, added/untracked=green, deleted=red, renamed=lavender,
  conflicted=bold red). Directories containing changes are tinted too.

  > **`!!` here means CONFLICTED, not ignored.** In `git status -s`, `!!` is
  > an ignored file — the least urgent state there is; in spyc's gutter it's a
  > merge conflict, the most urgent. Only the two-column *layout* is borrowed
  > from porcelain, so don't read the pair as git codes. Nothing on screen is
  > actually ambiguous — ignored files are dropped when status is decoded and
  > never reach the gutter — but the notation inverts git's urgency, which is
  > worth knowing before you skim past one.
- **`]g` / `[g`** jump the cursor to the next / previous file or dir
  with a non-clean git status. Wraps end-to-end so the chord is
  hold-to-cycle. Flashes "no git changes in this directory" when
  there's nothing to land on.
- **`:why-git`** dumps each column's git-marker refresh state: capture it
  the moment markers look stale. An ignored file never has a marker; `git
  check-ignore -v FILE` names the rule.
- **Changes outside the folder you are in**, such as an agent's edit to
  `docs/` while you look at `src/`, are looked for when an agent in the pane
  stops working, which is when the `*` by the branch catches up, and as you go
  up or to another folder. One no agent made waits for such a step or for `^L`,
  which looks without leaving. In a very large repository a change made within
  about a second of a step can stay unmarked until `^L`.
- **A file made as you arrive in a folder** is listed once spyc has begun to
  watch the folder, which in a very large tree can take a moment. `^L` reads the
  folders on screen again, if a file is ever missing. On a disk that keeps no
  time for its folders, `^L` is what finds a file made in that moment.
- **Very large trees, on Linux** — a listing of more than 16,384 folders, or
  an eighth of what `fs.inotify.max_user_watches` allows, is followed at its
  top only, so other programs keep their share. What is on screen still
  refreshes, but a git change far down isn't marked by itself: spyc looks for
  such changes again when you enter a folder or press `^L`, when an agent in
  the pane stops working, and when something at the top of the listing changes.
  A note says once that a listing is too large.
- **On a disk that stops answering** the markers and the branch stay as they
  were until it answers again. The panes, `Esc` and a quit don't wait for it.
  These keys on a file there still wait, and all of spyc with them: `Enter`,
  `D`, `R`, `dd`, `gb` and `^s |`. An agent there that asks spyc for its
  context is answered after a few seconds, without what is said of its own tab.

### A folder that is slow to open

A folder on a disk or network share that answers slowly, or not at all, holds
nothing else up: the panes, `^a` keys and other projects go on. The list stays
on the folder you are in, and after a moment the prompt line says `opening`.

- **What you type at the list waits** for the folder you asked for: `Enter`
  then `dd` asks about a file in the new folder, never in the one you are
  leaving. If the folder can't be opened, or you have moved to the pane, the
  other column or another project before it opens, those keys are dropped. A
  file reached by a link then stays closed, so no editor takes the pane from you.
- **Esc** gives up and stays where you are. It drops the keys typed since and any
  `spyc -c` command still waiting.
- **A folder you gave up on can be tried again.** The first few tries each ask
  the disk afresh. After four, a try waits for what those find, so it opens as
  soon as one is answered. Once 32 are waiting in all, no other folder is
  opened until one is answered, and spyc says so. Agents may have 16 of those
  waiting, so what they ask for leaves you the rest.

This holds however you got there: `Enter`, `e`, `u`, `:cd`, the keys that go to
a known place (`gh`, `gs`, `gp`, `gw`, marks), `J` and its history, a harpoon
slot, `gf`, the `F` and worktree pickers, a project you open or go back to, an
agent's `navigate_to` and the folder spyc starts in, whose list is empty until
it opens.

- **Column `b`** shows at once, blank, and fills once its folder has opened. If
  it can't be opened, or you press `Esc`, what was there before comes back: one
  column, a preview or the `b` you had.
- **`<Empty>`** is said only of a folder that was read and holds nothing.
- **`gf`, `gF` and a path opened from `^a u`** take the keyboard to the list. If
  no path is found, it goes back to the pane.
- **To ask for another folder** before the first has opened, press `Esc` first:
  what you type at the list waits, a `J` or a `:cd` too.
- **A folder an agent opens** takes no key from you. What you type at the list
  is for the rows you see until it opens, and `Esc` there gives it up. If you
  open a folder first, the agent is told to try again once it has opened.
  A column `b` it opens doesn't take the keyboard from a folder you are opening
  in `a`.
- **A prompt is about what you saw as you opened it.** If the list goes to
  another folder while you type, `c`, `M`, `!`, `;`, `:`, `+` and the others
  still act on the files you had selected and in the folder you were in, and
  `J` and `:cd` move the column you were in. A copy, a move or a removal ends the
  picks it works on and leaves any others. If a copy or a move fails, what it
  left undone is picked again, unless you have picked other files or left the
  folder by then. A pattern to pick by, or a `:` command of your own in Lua, then
  does nothing and says so.
- **A menu is for the entry it names.** If the list has changed under it, its
  next key does nothing but close it, and spyc says so.
- **Some things still wait for a disk that doesn't answer**, and all of spyc
  with them: a start in a folder there, before spyc has drawn anything, and
  restoring a session with a folder or a tab there. A project on a healthy disk
  can wait too, for one open or closed lately on the dead one, but `Esc` gives
  it up. `Space j` lists no closed project while the disk of any of them is
  dead.
- **A folder that is removed** while a column shows it sends that column to
  PROJECT_HOME, or to the nearest folder above that is still there.

## Two columns

The file area can split in two: a preview of the file under the cursor, or a
second, complete file list, each column labelled `a` and `b`.

- **^s |** (alias **^a |**) vertical (left/right) split of the file area. Opens
  (50/50) with a **preview of the file under the cursor** (markdown rendered) in
  the right column. Press it again **on a different file** to swap the preview to
  that file, keeping the layout; **on the same file** it closes. A directory
  isn't previewable: it warns, or with a split open closes it.
- **^s f** (alias **^a f**) flips the open split's **height**: *full-height* (divider runs the
  whole frame height; the pane is confined under the left column) ⇄ *top-only*
  (splits just the list; the pane stays full-width below both columns). Width and
  focused column carry across. The shape a split *opens* in is
  **`[layout] vsplit_mode`** — `"full_height"` by default, `"top_only"` for the
  old half-height open. The `^a |` / `^a f` aliases reach the split from the
  **pane**, which passes every key but the `^a` family to its program. `^a a` / `^a h` focus the left pane
  (a), `^a b` / `^a l` the right (b); `^a + / ^a -` resize the split width when
  a column is focused. From the bottom pane only `^a b` / `^a l` work, in a
  full-height split; `^a k` leaves the pane. The divider shows where your keys go: it is bright
  beside the focused column (in a full-height split, beside the pane too when
  the pane has focus) and muted elsewhere. Opinionated: exactly two file panes, labelled a/b
  (numbers stay for PTY tabs). The preview **live-reloads**: edit the file
  (in spyc's editor, an agent pane, or any external editor) and the rendered
  markdown updates on save without losing your scroll position, and re-wraps
  when you resize the column.
- **^s n** open a **second full file-commander** in the right column
  (`b`) — a complete browser, not just a preview: its own cwd, listing,
  picks, filter, sort, git markers, and harpoon. It opens *top-only*
  whatever `vsplit_mode` says (the pane stays full-width below two peer
  browsers); `^s f` makes it full-height. **^s x** closes it.
  (`^d` does *not* close it: it detaches, and the split comes back with
  the session.)
  `^a a`/`^a h` focus the left commander (a), `^a b`/`^a l` the right
  (b). Everything follows the focused column: navigation, `V`/`D`
  overlays, file ops (`O`/`+`), `!`/`;`/`$` shell cwd, the MCP
  context, and the per-column tools — **the finder (`F`)**, **`:grep`**, **MCP
  search**, and **harpoon** all scope to the focused column's *worktree
  root* (so `b` in a separate worktree searches its own tree, with its
  own pinned harpoon list). **g w** jumps the focused column to its
  worktree / repo root; `PROJECT_HOME` (jumped by `Space p`) stays the
  overall anchor. What changes on disk shows in both columns by itself,
  files and git markers alike, whichever has the keyboard. Over a flow-control-sensitive SSH or serial link,
  `^s` (XOFF) may be caught before spyc sees it.
- **W l** opens a **worktree picker** — `j`/`k` (or arrows) move the
  highlighted row, `gg` and `G` go to the first and last, `Enter`
  switches the *focused* column to it, `/` searches (the cursor lands on
  the match, and `n`/`N` take it to the next), and a number then `Enter`
  switches to the row numbered, `12 Enter` to row 12 (focus `b` first to
  put a worktree there). The number shows at the foot while you type it,
  and `Esc` drops it. The columns line up, a branch name past 40
  characters cut with `…`. Rows list the
  main worktree first, then the rest with the one updated last first,
  each showing the branch checked out in it and when it was last
  updated, in local time and how long ago: the newest change to a file
  or directory git doesn't ignore, so a build into `target/` doesn't
  count, or a commit or checkout there. The main one is marked
  **`(main worktree)`** and the one whose root the focused
  column is at `← current`. The marker is what tells you which
  row is your git home when a feature branch is checked out there
  directly — the branch column can't. With the MCP tools
  (`create_worktree` / `open_worktree` /
  `remove_worktree` / `clean_worktree`) an agent can spin up a worktree,
  open it in `b`, work, and tear it down — while `a` stays on the main
  branch.

## Picks and inventory

Two levels of selection for flexible file management.

**Picks** are per-directory multi-select:
- **t** toggle pick on the cursor entry
- **T** pick by glob pattern
- **^T** pick all / clear all
- **`]p` / `[p`** jump the cursor to the next / previous picked entry,
  wrapping end to end like `]g` / `[g`. A pick the `=` filter or a mask
  hides is passed over. Flashes "no picks in this directory" when there's
  nothing to land on.

**Inventory** is a file cache — yanked files are copied to a local cache
(`~/.local/state/spyc/inventory/`), persisted across sessions:
- **yy** yank file(s) into inventory cache (regular files only)
- **yf** yank the absolute path of the entry under the cursor, a file
  or a directory (or all picks, newline-separated), to the system
  clipboard — for one-off shell use without a pane
  (`git restore $(pbpaste)` etc.)
- **yd** yank the absolute path of the directory the focused column is
  in, whatever the cursor is on or is picked. Inside a mounted archive
  it is the path inside the archive, as the column shows it
  (`/work/pkg.zip/src`).
- **yp** yank visible pane output to the system clipboard
- **yP** yank the last prompt you typed into the pane to the clipboard
- **ya** yank the full pane scrollback (up to 10K lines) to the clipboard
- **:yank-lines N** yank the newest N lines of the pane to the clipboard,
  those that have scrolled off it too: `:yank-lines 150`. Blank rows below
  the last text don't count, and with fewer than N lines it takes them all.
  It has no key of its own: `map <F6> command yank-lines 150` gives it
  one

  *Clipboard backend:* macOS uses built-in `pbcopy`; Linux uses
  `wl-copy` (Wayland) or `xclip` / `xsel` (X11) — see INSTALL.md
  for setup. With no helper on PATH, yanks flash an actionable
  install hint. `[clipboard] via` (`.spycrc.toml`) routes to an
  OSC-52 terminal escape over SSH instead; `[clipboard] command` /
  `$SPYC_CLIPBOARD` overrides the backend entirely with a
  user-supplied command — see CONFIGURATION.md. Every verb that yanks
  text — `yf`, `yd`, `yP`, `yp`, `ya`, `:yank-lines`, a mouse drag, `^a u`
  Quick Select and the image overlay's `Y` — goes the same way, so the SSH and
  override behaviour is the same whichever one you reach for.

- **Y** remove cursor file from inventory
- **p** put all inventory files to the current directory
- **i** toggle the inventory view (replaces the file listing)
- **z** clear inventory (moves files to graveyard)

Inside the **inventory view** (`i`):
- **t / Space** tag items for partial put
- **p** put tagged items (or all) to cwd — removes from inventory
- **x / d** remove item to graveyard
- **ESC** return to directory view

A `p` that fails part-way, as on a full disk, or is cut short, as when the
terminal closes, leaves no part of the file and keeps the item. The file is made
in a hidden `.spyc-copy-` folder and has its name once it is whole, as with
[`c`](#file-operations). One that another program saved under that name meanwhile
stays, and the item is kept. On a disk that refuses the file's mode, the file is
put without it, no more open to others than the item was, and spyc says so. A `p` of several items
goes on past one that fails. It says how many weren't put, how many lost their
mode and why the first one did: `1 of 3 not put, 2 lost their mode: a.txt already
exists`.

Picks feed into file operations and shell commands, where they become
`%`. Inventory files are put down with `p` or piped to the pane with
`^a i`.

## File operations

- **c** copy selection to a destination. Where files of the same names are there
  already, `c` and `M` ask before they write anything, once for all you picked:
  `copy to ~/lib/notes? 12 files there would be replaced [y/N]`. One file is named. `y`
  replaces them, and any other key leaves everything as it was, with what you had picked
  picked again unless you have picked others since. A folder that is there is joined: what only it has stays, and where no
  file would be replaced nothing is asked. A file counts when it would be written again,
  though its text is the same. To count takes a while in a large folder or on a slow disk.
  The prompt row then says `counting (Esc stops it)`, and `Esc` or `^c` in the list stops
  it with nothing copied. The question waits while you type in the pane, a pager or
  another prompt, or are in another project, and nothing is copied until you answer. Until
  you have typed nothing for half a second, a `y`, `Enter` or a key that moves the cursor
  (`h` `j` `k` `l`, the arrows, `PgUp`, `PgDn`, `g`, `G`, `^f`, `^b`, `^u`) answers nothing,
  as you may have meant it for the list. The question then says `still open: pause, then y`.
  After a `y` the pause is a little longer, as a `y` may be held down. A paste is no answer
  either. Any other key is a no at once. After the pause a no does nothing more, whatever
  the key does in the list, the inventory or the graveyard. Only a key that begins something
  longer goes on with it: `:`, `/`, `=`, `!`, `;`, `c`, `M`, `J`, `F`, `T`, `+` and `O` open
  their prompts, `^a`, `^w` and `Space` begin their chords and `^d` detaches. Before the
  pause is over you may still be typing for the list, so a no then does its own work there
  too, and the second key of a chord, as the `j` of `^a j`, does what the two do together.
  But a key that would remove, purge, empty or move something, set a mark, close a tab or a
  column or run a command of your own is only a no: spyc says `nothing copied`, and you type
  it again if you meant it. `n` and `Esc` alone and `^c` are never more than a no. spyc
  counts the half second from when it sends the question to your terminal, so where the
  terminal is slow to show it, as over a slow link, a `y` you typed before you saw the
  question can be a yes. Your `y` is for the
  files as they were when spyc looked: one that came or changed since is left as it is,
  and what was to go there is skipped, `1 not copied: src/a.txt (one came there since
  spyc looked)`. The next `c` asks about it.
  A file is replaced only once the new one is whole: a copy that fails, as on a
  full disk, leaves the old file as it was and no part of the new one. A link
  there stays a link, and the file it leads to is replaced. A link you copy is made
  again as a link, and replaces nothing: one there with the same text stays, as when a
  `c` that failed part-way is made again, and anything else there is refused.
  A named pipe is made anew and never read. A socket or a device can't be copied: spyc
  brings the rest, names what it left out, `not copied: 'run/app.sock' (a socket)`, and
  keeps what had it picked. On a disk that ignores case, `Case` and `case` are one
  name, as two ways to write an accent are on most: spyc brings the first and skips the
  second, a folder with all that is in it, and goes on with the rest. So it does with two
  files of one name out of two folders. It says how many it skipped and names the first
  three, `1 not copied: src/case (Case is in its place)`, and keeps what had them
  picked. With more than three, `:events` lists them all.
  A `c` or an `M` replaces a file, and adds to a folder, only when that has exactly the
  same name. On such a disk `case` never replaces a `Case` that was there: it is skipped
  in the same way, also when you make the same `M` again. Give it another name there. A
  disk that changes the names it is given, as HFS+ does an accent, still knows a file
  you copy twice, but has both ways to write an accent for the same name. Two files of
  exactly one name out of two folders are no such case: a second `M` of the one skipped
  asks whether to replace the first.
  In a folder you may write to but not list, as a drop box is, spyc can't tell under which
  name a file is there. It brings what is new, and skips one whose place is taken: `one is
  there, in a folder you can't list`.
  A read-only file, another user's file and a file in a folder you can't write to are not
  replaced, and spyc says why. A read-only file of yours that is already the same is left
  as it is, so a `c` or an `M` that failed part-way can be made again. A `c` or an `M`
  that fails names the file it failed at. The file's other hard links keep the old text.
  A new file gets the ACL entries its folder gives to files, as any file made there.
  One that replaces a file has what that one would have with the new text written
  into it: on macOS the attributes, flags and ACL entries of the file you copied and
  the entries the old one had from its folder, on Linux the old one's attributes and
  ACL.
  If a link there leads back to what you copy, nothing is copied: `cannot copy
  onto its own source`, with both paths.
  Only a file of the same name in a folder is replaced: to type the name of a file
  that is there, for `c` or `M`, is refused, `'b.txt' is there already`.
  Until it is whole, the new file is in a hidden `.spyc-copy-` folder beside
  its place, which the list leaves out as it does every dotfile (`a`
  shows them). One that can't be removed doesn't stop the copy: `:events` names it, and the
  next copy there tries again. A copy runs in spyc itself, so it ends when you quit, when `^d`
  or `:upgrade` hands the session to another spyc, and when the terminal closes:
  the files that had arrived stay, and the one on its way goes with its folder.
  Where spyc can ask, it does first, for a move, a put, a removal, an undo and a
  worktree being made or removed too; a `^d` in a session that has its own jar
  only frees the terminal, and the copy goes on. A spyc killed with `kill -9`, or
  ended while the disk doesn't answer, leaves the folder, and the next `c`, `p` or
  restore of a file into the folder it is in removes it, but not one spyc was
  killed in the middle of making, which is yours to delete. One that another
  spyc is still copying into stays, and so does one you copy a file out of. In a
  folder that takes files and no folders, as an ACL can say, and where the path is
  nearly as long as the system takes, there is no such folder: the new file itself is
  hidden beside its place, as `.spyc-copy-` and six letters, or a shorter name where
  there is no room for that. The old file is as safe, and the new one goes with a copy
  that fails or a spyc that ends, but what a `kill -9` leaves there stays until you
  delete it. Where an ACL lets nothing in the folder be deleted, spyc gives the old
  file an ACL entry that lets you delete it, a moment before it is replaced: a spyc
  that ends just then leaves the old file with it
- **M** move selection to a destination. One on another disk is a copy, refused
  as above if a link there leads back, then a removal. Each source is removed only
  once every file of it has one of its own there: if not, it all stays, and spyc
  says which file and why. A file that another program changes or adds while the
  source is moved isn't removed. The copy keeps each file's and folder's mode, group, time
  and extended attributes, as far as the other disk can hold them and you may set them. On
  macOS a folder's ACL entries and flags are not kept. A folder that was there already
  keeps what it has, also when an `M` that failed is made again. A folder with a socket
  or a device in it isn't removed, as those can't be copied. A file or folder skipped as
  its name is taken, as with `c`, stays where it is. So does all of a folder it is in when
  that goes to another disk, beside the copy of the rest: `all of src is kept`. An exFAT
  disk, as many USB sticks are, may refuse to remove a file with an accent in its name that was
  made since you plugged it in: the file is copied, stays there too and is named, `it is
  copied, but its disk didn't remove it`. Plug the disk in again to remove it.
- **R** remove selection (with confirmation). The prompt counts
  files inside any selected directory and surfaces the total
  (`remove 2 file(s) + 1 dir(s) (recursive, 40 file(s))? (y/N):`) so the blast
  radius is visible before you press `y`. A large folder is counted while the
  prompt is up, which says `counting its files…` until the total is in; `y`
  then removes the same files, counted or not. While many earlier counts still
  wait on a disk that doesn't answer, it says `its files not counted`. Removed
  items go to the **graveyard** (see below) — recover with `:graveyard` or
  `:undo`.
- **+** create a new directory
- **L** long listing -- aligned table, name first (symlinks as
  `name -> target`), then mode, size, mtime, owner, group, links, octal,
  bytes, blocks, inode, atime/ctime/birth. The row is wider than a
  terminal, so it wraps, and with the name first a wrap only pushes the
  rarely needed columns down. Pager height fits the wrapped content. (Also reachable as `:longlist`.)
  On a single directory, `L` shows the directory's own row of that table,
  and under it the tree of sizes beneath it:
  each entry's size and size on disk, its share of its parent, and how many
  files it holds, largest first, filling in while the walk runs. A file with
  several hard links counts once, links are not followed, and the walk stays
  on the directory's own file system. Each directory lists its 20 largest
  entries and sums the rest on one line. It opens two levels deep: `zr` and
  `zm` open or close a level, `zR` and `zM` all of them, and `za` the
  directory at the top of the view.
- **:filetype** show the detected type of the selection
- **:chmod** chmod +x

  *(`:filetype` / `:chmod` are the rarely-used file ops — kept off the
  default keymap to keep it lean; bind a key if you use them,
  e.g. `map f command filetype`.)*

## Graveyard — soft-delete recovery

Files removed with **R** (and items expelled from inventory) go to
a **graveyard** at `$XDG_STATE_HOME/spyc/graveyard/`, compressed, with
their permissions (the executable bit included), modification time and,
where it can, owner, all of which a restore puts back. Extended
attributes, ACLs and macOS resource forks are not kept. A folder that has the
graveyard itself in it, such as `~/.local`, is not removed. A link is removed and
restored as a link, in the folder it was in.

A restore brings all of a file or a folder back, or none of it. It is unpacked in a
hidden `.spyc-copy-` folder, as with [`c`](#file-operations), and moved in once it is
whole, so one that fails, as on a full disk, or is cut short, as when the terminal
closes, leaves nothing, and the entry stays in the graveyard. Ending spyc waits a
second at most for that folder to go, so a large one may stay until the next restore,
`c` or `p` there. A folder of the same name that is there takes what it hasn't got,
unless a file is in both: then nothing is restored.

- **`:graveyard`** — open the graveyard view (newest entries first). It
  has no default key; bind one with `map <KEY> command graveyard`
- **`:undo`** — restore the most-recent entry to its original path
- Inside the graveyard view:
  - **`p`** — restore the cursor entry to the current dir (cwd)
  - **`P`** — restore to its original path (refuses to clobber an
    existing file; flash error and you can fall back to `p`)
  - **`dd`** / **`x`** — purge cursor entry to the system trash
    (out of spyc, into Finder / Files / etc.)
  - **`Z`** — purge ALL entries to the system trash (single-key
    confirm)
  - **`Esc`** — close

When the graveyard exceeds 500 MB at startup, the **oldest entries
cascade to the system trash** (FIFO) until the total falls below
the cap. A flash tells you how many were moved. Net flow:
`R` → graveyard (compressed, undo-able from spyc) → system trash
(uncompressed, browsable from the OS).

## Marks

Vi-style named bookmarks for fast navigation:

- **m{a-z}** set a mark at the current directory + cursor position
- **'{a-z}** jump to a mark
- **''** jump back to the previous directory (like `cd -`)
- **\`** jump to the start directory (editable via `gS` or `:startdir`)

## Harpoon — pinned working set

Inspired by ThePrimeagen's neovim plugin: a small, hand-curated,
**per-worktree** ordered list of file (or directory) pointers for
muscle-memory navigation. Up to 9 slots, saved on every change.

- **Ha** harpoon the cursor file/dir (append; idempotent; capped at 9)
- **Hx** un-harpoon the cursor file/dir
- **H1**..**H9** jump to slot N — chdirs to the slot's parent and
  places the cursor on the file (or chdirs into the directory).
  Spyc lets *you* pick the verb afterwards (Enter, V, ^a s); the
  jump itself is just navigation.
- **Hh** open the harpoon menu — modal overlay where you can:
  - **j/k** move cursor / **g**/**G** first/last
  - **K/J** swap slot up/down (reorder)
  - **dd** delete the slot under the cursor (vim-style: first `d`
    arms, second `d` confirms; any other key cancels)
  - **1**..**9**/**Enter** jump and close
  - **q/Esc** close
- **=h** (or `:limit h`) limits the file list to harpoon entries.
  Ancestor directories are included automatically — if
  `src/foo/bar/hello.c` is harpooned and you're viewing `src/`,
  `foo/` shows up so you can drill in.

Each worktree keeps its own list, under
`$XDG_STATE_HOME/spyc/harpoon/`: the focused column's worktree root
picks it (else `PROJECT_HOME`), so a second column in another worktree
has its own slots and never jumps you into the wrong worktree's copy of
a file. Outside a repo with no `PROJECT_HOME`, the `H` keys flash a hint
and do nothing.

## Ignore masks & filtering

Two toggle-able filter masks to hide clutter:

- **a** toggle mask 1 (dotfiles by default)
- **o** toggle mask 2 (build artifacts by default)

Masks are configurable in `.spycrc.toml` — you can define custom glob
patterns for each group.

**Temporary filter** (`=`): type a glob pattern to temporarily hide
non-matching files — same matcher as `/`, so `^`/`$` anchor it
(`=^2026` keeps only names starting with `2026`). `=!` shows only
picked files. `=git` (or `=g`)
shows only files appearing in `git status` — modified, staged,
untracked, deleted, renamed, conflicted — plus parent directories
that contain such files (so you can navigate into changed subtrees),
and follows git as files change.
`=h` shows only the harpoon entries plus their ancestor
directories (see "Harpoon" above). `=` with an empty pattern clears
the filter. The active filter is shown in the status bar. Cleared
automatically when changing directories.
