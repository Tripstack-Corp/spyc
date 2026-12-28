# spyc keybindings

The complete keymap, and the `:` commands. Press `?` inside spyc for the same
reference as an overlay; this file is the browsable version. The keys you'll use
most are in the
[tour](TOUR.md#keybindings).

Binding tiers (see [DESIGN.md](../DESIGN.md) → "Binding taxonomy"): **frame**
keys drive the file view (letters / `g` / `H` / `[`/`]`); **pane** keys use the
`^a` prefix; **global** workspace ops are on the `Space` leader. The mouse is
bound too, and on by default — see [Mouse](#mouse).

## Keys of the view you are in

While the prompt row is idle, it shows a few keys of the view you are in: the
file list, the inventory, the graveyard, the pane, or a pager beside them. A key
you have rebound shows as you bound it, and `?` opens on the same keys, above the
full reference. `:hints off` clears the row for the rest of the run, and
`[ui] menu_hints = "off"` for good. A key that would do nothing just now is left
out, such as `^a v` over a full-screen program that isn't an agent. Where the
row has no room for the menu's key, the status bar ends with `. menu` until you
first open a menu.

## Navigation

| Key | Action |
|-----|--------|
| `h` `j` `k` `l` / `←` `↓` `↑` `→` | Move (counts work: `5j`, `10k`) |
| `0`-`9` `<motion>` | Count prefix (e.g. `5j`, `10k`) |
| `gg` / `G` | Top / bottom of the grid column the cursor is in |
| `^B` / `PageUp` | Previous page |
| `^F` / `PageDown` | Next page |
| `Enter` | Descend into dir or view file in pager |
| `e` / `v` | Descend into dir or open file in `$EDITOR` |
| `dd` / `Ndd` | Remove cursor entry (+ N-1 below) to the graveyard (confirm with `y`) |
| `R` | Remove selection (picks, else cursor) to the graveyard |
| `V` | Open `$EDITOR` in top pane (bottom pane stays visible) |
| `D` | Open file in the in-app pager in top pane (bottom pane stays visible) |
| `.` | Menu for the entry under the cursor: each row shows its key. `↑`/`↓` highlight a row, `←`/`→` move across its columns, `Enter` fires it, `Esc` closes; any other key closes the menu and does what it always does |
| `u` / `-` | Climb to parent |
| `Esc` | While a folder is opening, give up on it and stay |
| `/` | Search current listing (incremental; glob-aware, `^`/`$` anchors) |
| `n` / `N` | Next / previous match of the last search |
| `~` / `Home` | Jump to home (`H` is the harpoon prefix) |
| `gw` | Jump the focused column to its worktree / repo root |
| `J` | Jump to any path; with nothing typed, `Enter` takes the newest path the pane printed |
| `F` | Project-wide fuzzy filename finder (gitignore-aware) |
| `:grep <pat>` | Project-wide content search (embedded ripgrep matcher) |

## File operations

`%` expands to the current selection in any prompt (e.g. `M` then `%.bak`), and `%%` is a literal `%`.

| Key | Action |
|-----|--------|
| `c` | Copy selection to a destination (prompt) |
| `M` | Move / rename selection (prompt) |
| `+` | Make a new directory (prompt) |
| `O` | Create a new file in `$EDITOR` (prompt) |
| `L` | Long listing — wide aligned table (name, mode, size, mtime, …); on a single directory, the tree of sizes beneath it |
| `S` | Cycle sort: name → size → mtime → ext |
| `:longlist` | The same as `L` |
| `:chmod` | Make the selection executable (`chmod +x`); it takes no mode |
| `:filetype` | Show the detected type of the selection |

## Picks & inventory

**Picks** are per-directory multi-select. **Inventory** is a persistent
file cache that survives across sessions.

| Key | Action |
|-----|--------|
| `t` | Toggle pick |
| `T` | Pick by glob |
| `^T` | Pick all / clear all |
| `]p` / `[p` | Cursor to next / prev picked entry (wraps) |
| `yy` | Yank to inventory (copies file to cache) |
| `yf` | Yank the absolute path of the file or directory under the cursor (or picks) to clipboard |
| `yd` | Yank the absolute path of the column's directory to clipboard (inside an archive, the path inside it) |
| `yp` | Yank visible pane output to clipboard |
| `yP` | Yank last typed prompt to clipboard |
| `ya` | Yank full pane scrollback to clipboard |
| `:yank-lines N` | Yank the pane's newest N lines to clipboard, scrolled off or not |
| `Y` | Remove cursor file from inventory |
| `p` | Put inventory files into cwd |
| `i` | Toggle inventory view |
| `z` | Clear inventory (moves entries to the graveyard) |

Inside the inventory view: `t` / `Space` tag-untag for a partial put,
`p` puts tagged (or all) to cwd, `x` / `d` removes an item (to the
graveyard), `Esc` / `i` returns to the directory view.

> Yank-to-clipboard uses `pbcopy` on macOS and `wl-copy` / `xclip` /
> `xsel` on Linux (auto-detected). Install one of those on Linux —
> see [INSTALL.md](../INSTALL.md#clipboard-helper-linux-only).

## Graveyard (R-undo + soft-delete recovery)

Files removed with **`R`** (and items expelled from inventory) go
to a per-user **graveyard** as compressed `tar.zst` blobs (mode
bits + mtime preserved). Recover with `:graveyard` or `:undo`. When the
graveyard exceeds 500 MB at startup, the oldest entries cascade to the system
trash so OS-native recovery still works.

| Key | Action |
|-----|--------|
| `:graveyard` | Open graveyard view (newest first; bind a key with `map KEY command graveyard`) |
| `:undo` | Restore most-recent removal to its original path |
| `p` (in view) | Restore cursor entry to cwd |
| `P` (in view) | Restore cursor entry to original path |
| `dd` / `x` (in view) | Purge cursor entry to system trash |
| `Z` (in view) | Purge ALL entries to system trash (confirm) |

## Git views

In-house gix-backed diff / show / blame pager views (in-process, no
`git` subprocess) — syntax-highlighted, side-by-side or unified (`|`
toggles), intra-line change highlighting (per-character by default;
`[diff] intraline = "word"` for whole-token marking).

| Key | Action |
|-----|--------|
| `gd` | Diff vs HEAD for the selection (staged + unstaged + new) |
| `gD` | Staged-only diff (`git diff --cached`) |
| `gu` | Unstaged diff (`git diff`) — what changed since you staged |
| `gm` | The selection's changes since the branch left the repo's base branch (`main`), committed or not |
| `gM` | The whole branch's changes since it left the repo's base branch (`main`), committed or not, wherever the cursor is |
| `:diff [<base>]` | The whole branch's changes since it left `<base>` (any rev; default the repo's base branch), committed or not. A local branch with an `origin/` copy counts from the later of the two forks |
| `gb` | Blame the cursor file |
| `gr` | Restore a deleted (struck-through) file from git |
| `]g` / `[g` | Cursor to next / prev git-changed entry (wraps) |
| `\|` (in view) | Toggle side-by-side ⇄ unified layout |

## Split pane

The pane is a real pty -- it runs `claude` by default, but any command
works. Prefix is `^a` (screen-style); `^w` also works. With
`[pane] ctrl_w_prefix = false`, `^w` is an ordinary key while the pane has the
keyboard, so it reaches the pane's program, and arms the prefix only from the
file view.

| Key | Action |
|-----|--------|
| `^\` / `F10` / `^a \` | Toggle pane |
| `F9` | Open pane with `claude --resume` |
| `^a j` / `^a k` | Switch focus |
| `^a c` | New tab: asks for the command, opens in the project home |
| `^a C` | New tab: asks for the command, then the directory |
| `^a n` / `^a ]` | Next tab |
| `^a p` / `^a [` | Prev tab |
| `^a K` / `^a x` | Close tab (ends its program; confirms first while that still runs, or may, as an `[exited ?]` tab's may; if that tab has gone by the time you answer, no other closes) |
| `^a 1`..`9` | Switch to tab N |
| `^a ^a` | Jump to last-active tab |
| `^a r` | Rename tab |
| `^a R` | Restart tab in place, keeping its number; an agent picks its conversation back up (confirms first while its child is still running) |
| `^a F` | Fork the tab: claude and codex branch its conversation into a new tab, and a shell tab opens a copy at its cwd (agy and zot can't branch) |
| `^z` | Suspend / resume the pane's child (💤); a shell tab's `^z` forwards as usual |
| `^a s` | Send selection paths to pane (relative to the pane's own cwd, else absolute; a directory ends in `/`) |
| `^a P` | Pipe file contents to pane |
| `^a i` | Pipe inventory file contents to pane |
| `^a >` | Send the lines held for a shell that would run them, and let its later pastes straight in |
| `^a Del` | Drop the lines held for a shell, and what was typed after them (Delete or Backspace) |
| `^a z` | Zoom the active region — list or bottom pane (fullscreen toggle) |
| `^a +` / `^a -` | Grow / shrink the focused split (pane height or vsplit width) |
| `^s \|` / `^a \|` | Vertical split — open / close (live-reloading preview of the cursor file; on another file it swaps the preview) |
| `^s f` / `^a f` | Vertical split — flip the height: full-height ⇄ top-only (opens per `[layout] vsplit_mode`) |
| `^a a` / `^a h` | Focus column `a`, the left one |
| `^a b` / `^a l` | Focus column `b`, the right one |
| `^a d` | Toggle the fade on whatever lacks the keys: the other column, the list, the pane, the scrollback or a `D` pager |
| `^s n` | Open a second file-commander (column b, at PROJECT_HOME; top-only, `^s f` for full-height) |
| `^s x` | Close the second file-commander (quitting keeps `b` open for `-r`) |
| `^a u` | Quick Select — labeled picker for URL/path/SHA/IP |
| `^a .` | Menu for the active pane tab, titled with its name and why its agent needs you: restart, suspend, fork, rename, close, info and the rest, each with its key (keys as in `.`'s menu) |
| `:start-held` | Start every tab of this project that a copy of a session left unstarted, after one question naming each command; also in such a tab's menu |
| `:pane-info` | What the active pane tab runs, in the pager: the command spyc started, its jar, and the process in front of its terminal now (pid, command line, working directory) |
| `^a v` | Pane scrollback in the in-app pager (search, jump, visual yank) |
| `^a t` | Open the active `agy` tab's thinking history in the in-app pager (`r` reloads) |
| `Ctrl+J` | Newline in pane (multi-line input) |
| `^a ↓` | Send a literal `^a` to the pane (e.g. so Claude receives it) |
| `^w ^w` / `^w ↓` | Send a literal `^w` to the pane: a shell's word erase, an agent's delete-word |
| `^a Esc` | Send a plain `Esc` to the pane, on any terminal: interrupts a working Claude past the vim-mode `Esc` guard |
| `Shift-Esc` | In a Claude tab, a plain `Esc` past the vim-mode `Esc` guard, on a terminal that reports Shift ([details](features/agents.md#claudes-vim-mode-and-esc)) |
| `^a !` | Go to the agent that needs you, in any project (as `Space !`) |
| `^a g` / `:images` | Image-gallery popup: what the agent received + what you've pasted but not sent (`j`/`k` move, `Enter` view, `q` close) |
| `gf` | Jump to file path in pane output |
| `gF` | Jump to file + open at referenced line |

## Pager

Press `Enter` on a file to view it in the built-in pager with
syntax highlighting, search (`/` forward, `?` backward; `n` / `N`
repeat), line numbers, hex dump, markdown rendering, and ANSI colour
support. Press `H` (or `F1`) inside the pager for its own help overlay.

`Enter` on a **PNG / JPEG / GIF / WebP** shows the picture full-screen
instead (detected by magic bytes, not the extension). Its verbs:

| Key | Action |
| --- | --- |
| `s` | save a copy (an image file reports where it already is) |
| `y` | copy the image to the clipboard |
| `Y` | copy the file path (a diagram: its mermaid source) |
| `b` | flip to a base64 text buffer |
| `o` | open in the OS image viewer |
| `c` | light/dark toggle (mermaid diagrams only) |
| `q` / `Esc` / `i` | dismiss |

On a terminal with no graphics protocol the picture can't be drawn
inline; `o` still opens it externally.

The pager isn't limited to a centred overlay. It can also mount
in place:

- **`D`** opens the cursor file in the **top pane** (bottom pane
  stays visible alongside).
- **`^a v`** mounts a frozen snapshot of pane scrollback in the
  **bottom pane** (line numbers off by default;
  `[pager] scrollback_line_numbers` turns them on). On an agent tab it shows the
  agent's transcript instead whenever the terminal has nothing to
  show; `T` swaps between the two when both exist, `t` toggles
  tool-call lines, `c` hides or shows a transcript's times, `r` reloads. Scrolling down past the end exits back
  to the live pane, same as `Esc`.
- **`^a t`** mounts the active `agy` tab's thinking history in the
  **bottom pane**: each turn's prompt, then the reasoning recorded for it
  (`r` reloads, `Esc` or scrolling down past the end exits back to the
  live pane).

### Markdown outline

In a rendered Markdown view (`.md` / `.markdown`, or after `m` toggles back from
source), the pager knows the document's headings:

| Key | Action |
| --- | --- |
| `za` | Fold / unfold the section you're reading — the nearest heading at or above the top of the view |
| `zM` | Collapse every section |
| `zR` | Expand everything |
| `[[` / `]]` | Jump to the previous / next heading |
| `O` | Show / hide the outline beside the text, in every pager until you quit spyc |
| `Tab` | Give the outline the keys, or give them back to the text |
| `<` / `>` | Outline narrower / wider, as dragging its edge does |

While the outline has the keys:

| Key | Action |
| --- | --- |
| `j` / `k` (`↓` / `↑`) | Next / previous heading, its text shown at once |
| `g` / `G` (`Home` / `End`) | First / last heading |
| `Enter` | Read there: folds that hide it open, and the text has the keys again |
| `Esc` / `q` | Close the pager, as anywhere in it |

Any other key does what it does in the text.

A collapsed heading is marked `▸ N lines`, and folding a section takes its
nested subsections with it — `##` swallows the `###`s under it and stops at the
next `##`. These are inert on any other pager, and while `m` is showing the
Markdown *source*, which the outline doesn't index.

### Directory tree

`L` on a single directory shows the tree of sizes beneath it, which opens two levels deep:

| Key | Action |
| --- | --- |
| `zr` / `zm` | Open one more level / close the deepest open one |
| `zR` / `zM` | Open every level / only the first |
| `za` | Open or close the directory at the top of the view |

Inside the pager: `/` search with `n`/`N`, `:N` jump-to-line,
`V` arms visual line mode — first `V` places a line cursor you
move to the exact start line, a second `V` anchors the selection
(`y` yanks the line range); `^v` places a cursor: move it to a corner and
press `^v` again to select a rectangle, or `V` to select lines.

## Shell

| Key | Action |
|-----|--------|
| `!` | Captured command -- streams into pager |
| `!!` | Repeat last command |
| `!?` | History editor (vi-editable, searchable) |
| `;` | Foreground command (top, vim, etc.) |
| `$` | Drop into `$SHELL` |
| `Space m` | The make menu: the targets of the Makefile under the cursor, or in the column's directory; a row runs one as a `!` capture (`^a Space m` from the pane) |
| `:exec` | Run the executable under the cursor, its output in the pager |
| `:setenv [-p] NAME=VALUE` / `:unsetenv NAME` | Set an environment variable for this project (`-p` saves it), or take one back |
| `:make [target…]` | Run Makefile targets as a `!` capture from the column's directory, each word its own argument (`:make check V=1`); bare, open the make menu |
| `:remote connect <host>` | Connect to a host named in `[remote.hosts]` and put this build there when it isn't; the status line says how it went |
| `:tab @<host> [command]` | Open a pane tab whose program runs on a host named in `[remote.hosts]`, in your home there; with no command, your shell there |
| `:` | Command line (`:cd`, `:sort`, `:limit`, `:grep`, `:fg`, `:task`, `:q`) |

`%` in any command expands to the current selection, relative to the directory the command runs in (`./%` runs the selected script); anything outside it stays absolute. `%%` is a literal `%`: `!printf '%%s\n' %` prints each selected name.

`Tab` completes the last word of a `!`, `;`, `:!` or `:;` line as a path, escaped as a shell's own completion writes it (`q3\ notes.txt`, `50%%.txt`), so a name holding spaces or shell characters stays one word. It goes on from a prefix typed quoted or escaped.

While a `!` capture is running in the pager:

| Key | Action |
|-----|--------|
| `^C` | Interrupt the running capture: `SIGINT` to the command in its terminal's foreground, as a terminal's `^C` would, a raw-mode reader included. One whose jar is still starting is cancelled, and never runs |
| `^\` | Hard-kill the running capture: `SIGKILL` to the command and its shell, a job that ignores the hangup included |
| `^Z` | Send to background; resume later with `:fg` |

## Background tasks & buffer history

Long captured commands shouldn't lock you out of spyc.

| Key | Action |
|-----|--------|
| `^Z` | (in `!` pager) send the running task to the background |
| `:fg` / `:fg N` | resume the most-recent (or specific) backgrounded task |
| `gB` / `:task N` | open the *task viewer* -- a peek view without taking ownership |
| `[t` / `]t` | (in pager, chord) cycle the task viewer prev/next by id |
| `:pause [N]` / `:resume [N]` | pause / continue a backgrounded task, the most recent or task N |
| `:task-drop [N]` | take an ended or detached task out of the list; a detached one's program runs on, and `:resume` (or `C`) takes it back instead |
| `:task-to-pane [N]` | move a backgrounded task to a new pane tab |
| `:pane-to-task [N]` | move the active pane tab, or tab N, to the background tasks |
| `S` / `C` | (in task viewer) pause / continue the underlying task |
| `gp` | reopen the most-recently-closed pager buffer |
| `:bprev` / `:bnext` | walk pager buffer history back/forward |
| `[b` / `]b` | (in pager, chord) walk buffer history back/forward |

Backgrounded tasks render in the pane divider as `[N+]` (running, new
output), `[N●]` (running, quiescent), `[N⏸]` (paused via `S`), `[N✓]`
(exit 0), `[N✗]` (non-zero / killed / crashed), `[N?]` (no exit to judge
by: its jar lost it or never learned it), in a distinct colour from pane
tabs.
When a viewed task exits, closing the task viewer pushes its
final rendered view into the buffer-history stack so `[b` walks
back to it later.

## Marks & filters

| Key | Action |
|-----|--------|
| `m{a-z}` | Set a bookmark |
| `'{a-z}` | Jump to bookmark |
| `''` | Jump back (like `cd -`) |
| `:marks` | List the bookmarks |
| `` ` `` | Jump to start dir (set with `gS` or `:startdir`) |
| `a` | Toggle dotfile filter |
| `o` | Toggle build artifact filter |
| `=` | Temporary glob filter (`=*.rs`, `=^2026`, `=!` picks, `=git` git, `=h` harpoon) |

## Harpoon (per-worktree pinned files)

A small ordered list (max 9 slots) of files / dirs you're cycling
between. Persists per worktree (the focused column's repo root,
else `PROJECT_HOME`), so a second column in another worktree keeps
its own list.

| Key | Action |
|-----|--------|
| `Ha` | Append cursor file/dir to harpoon |
| `Hx` | Remove cursor file/dir from harpoon |
| `H1`..`H9` | Jump to slot N (chdir + place cursor) |
| `Hh` | Open harpoon menu (j/k, K/J reorder, dd delete) |
| `=h` | Limit listing to harpoon entries (incl. ancestor dirs) |

## Project home & session

Each project has a `PROJECT_HOME` (a sticky project root), and each spyc
run a session name (a spice-themed label like `SAFFRON_CUMIN`). Both
appear on the top bar and persist across `spyc -r`.

| Key | Action |
|-----|--------|
| `Space p` | Jump to `PROJECT_HOME` (leader; `^a Space p` from the pane) |
| `gP` / `Space P` | Set `PROJECT_HOME` to current directory |
| `Space n` | Open a directory as a project, and go to it |
| `Space x` | Close the project in view (asks first while anything in it runs, or an `[exited ?]` tab's program may) |
| `Space j` | List the open projects, to go to one, and those closed lately, to reopen one (`j`/`k` + Enter, or `1`-`9`; `K`/`J` move the highlighted project up or down) |
| `Space Space` | Go to the project you were in last |
| `Space 1`..`Space 9` | Go to open project N |
| `Space ]` / `Space [` | Go to the next / previous project, wrapping |
| `Space !` / `^a !` | Go to the agent that needs you, in any project: the longest-blocked first, then one that failed, then a done you haven't seen; again for the next one |
| `Space b` | The agent board: every agent in every open project, under what it needs from you and why (`j`/`k` + Enter to go to one, `s` to mark its finished turn seen, `<` to put it off until its state changes, `/` to search, `q` to close) |
| `gS` | Set start dir (target of `` ` ``) to current directory |
| `:project [.\|<path>\|clear\|config\|name [NEW]]` | Manage `PROJECT_HOME`; `config` opens the project's own config file, `name` shows or changes the project's name |
| `:startdir [.\|<path>]` | Manage start dir |
| `:order [N]` | Move the project in view to place N of the open projects; bare, show their order |
| `:name <NEW>` | Rename the active session, refused while another running session, or a saved one no spyc runs, goes by that name |
| `:whoami` | Show `user@host` in the status line |
| `Space s` / `I` | Session info (pid, rss, counts) |
| `?` / `F1` / `Space ?` | This help overlay |
| `Space a` / `:about` | The about page |
| `Space w l` / `Space w n` / `Space w d` | Worktree list / new / delete (`W l` / `W n` / `W d` in the file list) |
| `Q` / `ZZ` / `:q` | Quit, saving the session and ending its tabs, background tasks and running `!` command. `Q` and `ZZ` want a second press within two seconds; `:q` quits at once, or asks `[y/N]` while a tab or task is still running, an editor is open, an `[exited ?]` tab's program may be, a copy or other work on files is, or an archive has unwritten changes. Where `^d` would keep them running, the warning says so |
| `^d` / `Space d` / `:detach` | Detach: spyc runs on with its tabs, and `spyc attach` brings it back. From the agent pane, where `^d` is the program's, it's `^a Space d`. The first `^d` after `spyc` or `spyc -r` asks before it drops unwritten archive changes or input a program hasn't read, or cuts a copy short. It waits for a tab still starting, then goes by itself if you did nothing meanwhile: `Esc` or `^c` in the list or the pane stops the wait. An editor open refuses it. `spyc attach -d` in another terminal does it from there |
| `:attach` | List the other sessions running, with their projects |
| `:attach project NAME` | Bring session NAME's projects into this spyc, their tabs running on; that session ends. When another terminal has it, spyc asks first and only `y` brings it |
| `:detach project [NAME]` | Move the project in view, or the open one named, into a session of its own, its tabs running on; `spyc attach` reaches it by the name spyc shows |
| `:attach tab NAME` | Bring session NAME's tabs into the project in view, their programs running on; that session ends. It asks first as `:attach project` does |
| `:detach tab [N]` | Move the active tab, or tab N, into a session of its own, its program running on; its project stays here |
| `:upgrade` | Move the session to the spyc installed since this one started, its tabs running on. It asks first when that one is older, and only `y` moves it; and it asks before it drops unwritten archive changes or input a program hasn't read, or cuts a copy short |
| `q` | Doesn't quit: flashes a hint instead, keeping the key for macro recording |
| `gV` / `:version` | Show the spyc version |

The **leader** (`Space`, or `^a Space` from the agent pane) opens a
global/workspace menu: `Space w l\|n\|d` (worktree list/new/delete),
`Space m` (the make menu), `Space p` (project home), `Space P` (set it here), `Space n` / `Space x` / `Space j` /
`Space Space` / `Space 1-9` / `Space ]` `Space [` (projects), `Space !` (the agent that needs you),
`Space b` (the agent board), `Space s` (session info), `Space d` (detach), `Space ?` (help),
`Space a` (about). Hold it to see the which-key popup. `W l` / `W n` /
`W d` is a list-focus alias for the same worktree list / new / delete. Delete
asks about the worktree you are in, by its own path from any folder of it, and
then lists the repository's main checkout.

`PROJECT_HOME` starts as the directory you launched spyc in, a repository or
not. New pane tabs open in `PROJECT_HOME`, or the project's start dir
when it has none; set `[pane] new_tab_cwd = "worktree_root"` to open them
at the focused column's worktree/repo root (`gw`'s target) instead, or
`"browse_dir"` to open them in the current listing dir.

## Display & config

| Key | Action |
|-----|--------|
| `C` | Toggle colors / mono |
| `^L` | Redraw, and look for new files and git changes again |
| `^R` | Reload config (also auto-reloads on save) |
| `Esc` (×2) | Cancel a prompt (`Esc`→Normal→`Esc`→cancel) |
| `:activity` | Toggle the activity monitor; `:activity transparent\|solid` → overlay style (transparent by default); `:activity dump` → per-pane why-status report, plus each MCP connection and the tab it's bound to |
| `:archive` | Mounted archives: `info` / `list` / `write` / `discard` / `unmount` / `cancel` (mounting is `Enter` on the archive) |
| `:agent` | `list` / `registry`: the agent tabs and the scope claims, in the pager; `hud off\|compact\|full\|info\|dump`: the agent strip |
| `:why-status` / `:why-git` | Why the active tab's dot shows what it does / each column's git-marker state, in the pager |
| `:dump-scrollback` | Write the active pane's scrollback to `spyc-scrollback.txt` in the state directory |
| `:set KEY=VALUE` | Change a setting for this run: `sort` or `flags` |
| `:hooks` | Each agent's wiring into spyc: `on` / `on!` / `off` / `ask` `[agent]`; bare lists the answers |
| `:hints` | The menu hints that have faded, in the pager; `:hints reset` brings them all back. `:hints off` / `:hints on`: hide or show every key hint for this run, the prompt row's keys included |
| `:startup-tabs` | Where launch's pane tabs come from; `forget` re-asks about a project `.spycrc.toml`'s list |
| `:skill` | Agent skill: `status` / `update` / `remove` / `ask` |
| `:lua` | Lua engine: `status` / `on` / `off` / `reload` |
| `:stderr` | What spyc's own stderr received this run, in the pager; the status bar's `⚠N` counts lines not yet seen, and clicking it opens this too |
| `:events` / `:log` | The session's event log in the pager, newest last: every message the status line showed, with its time, its project and tab, and the pane and project ids to trace it by, kept across crashes, `^d` and `:upgrade` |
| `:prompt` | Type a `[prompts]` template into the active pane tab (`:prompt <name>`); bare `:prompt` lists them |
| `:notify test` | Fire every notification channel to verify setup |
| `:date` | Show date/time (UTC) |

## Mouse

Real mouse reporting, **on by default** (`[mouse] capture`). Not keys, but part
of the keymap in the sense that matters: these are bindings you can hit without
meaning to.

The wheel scrolls **whatever is under the pointer**, not whatever has keyboard
focus.

| Gesture | Action |
|-----|--------|
| Wheel | Scroll the region under the pointer — file list, pager, or pane |
| Wheel over a pane | Whatever that agent can receive: forwarded to a mouse-aware child, else its own scroll keys; over codex it drives the `^T` transcript |
| Left click | Focus that region — and click *through* to a mouse-aware child |
| Left click on a pane tab | Switch to that tab |
| Left click on a project's label (status bar) | Go to that project, as `Space N` does; on the collapsed count (`2/4`), list the projects, as `Space j` does |
| Drag a project's label along the status bar | Move that project to where you let go, as `:order` does |
| Left click on the status bar's agent | Focus the pane |
| Left click on the status bar's session | Open the `:` line holding `name` and the session's name, to rename it |
| Left click on the background tasks' tags (divider), or `bg:` (status bar) | Open the task viewer, as `gB` does |
| Left click on a prompt's `y` or `n` (`[y/N]`), or a consent's `[y]` or `[n]` | Answer it, as the key does |
| Left drag | Select text: pager content, an agent tab's or a non-mouse pane's held grid, any chrome row, or file-list rows. Release copies |
| `Ctrl` + left drag (pane) | Select through spyc even when the child uses mouse reporting. The grid stays fixed during the drag; release copies it and resumes live output. The terminal must forward Ctrl+left events; see [selection caveats](config/mouse.md#selecting-text) |
| `Ctrl` + left click (pane) | See [selection caveats](config/mouse.md#selecting-text) for click behaviour |
| Left click on a folder in the status bar's path | Go up to it, as `u` does that many times |
| Left click beside a centred pager | Close it, as `q` does |
| Double click on a file row | Do what `Enter` does: go into a directory, open a file in the pager |
| Double click on a chrome row | Select and copy that whole row — the status line, the divider, a flashed error |
| `Ctrl` + left drag (list) | Copy absolute paths instead of names |
| Middle click | Paste the clipboard |
| Right click on a file row | Move the cursor there and open that entry's menu, as `.` does |
| Right click on the pane | While its program runs: focus it and open the active tab's menu, as `^a .` does |
| Right click on a pane tab | Switch to that tab and open its menu |
| Right click on the pane divider, off the tabs | Focus the pane and open the `pane tabs` menu: new, next and previous tab, zoom, grow, shrink |
| Right click on the background tasks' tags, or `bg:` | Open the `tasks` menu: the task viewer, then each task's `:fg N`, which a click brings back |
| Right click on the split's divider | Open the `split` menu: flip height, focus a column, dim, and close the preview or the second commander |
| Right click on a project's label (status bar) | Go to that project and open its menu: close, jump home, re-home here, then the projects' list, new, next, previous and the agent that needs you. With one project open, its segment opens the same menu, less close and stepping |
| Right click on the status bar's count, git, agent or session | The projects' rows; the worktree list and new, delete at the root of a clean linked worktree, `gd` while the repo has changes, and `gM`, the whole branch's changes; the active tab's menu, as `^a .`; the session's info, and `:name`, which opens the `:` line holding `name` and the session's name to edit |
| Right click on an open pager | Focus it and open its menu: a running `!` capture's background, interrupt and kill (anywhere on screen); the task viewer's foreground, pause or continue, interrupt, move to a pane tab, next and previous task; save and close |
| Right click anywhere else | Open the leader menu |
| Any click outside an open menu | Close it, and nothing else |
| Left click on a menu row | Do what its key does; a range row (`1-9`) names its keys |
| `Shift` + drag | Your terminal's own selection, bypassing spyc (Option/Fn on iTerm2) |

iTerm2 keeps a plain right click for its own menu: hold `⌃` to send it to
spyc ([each terminal, measured](config/mouse.md#which-right-click-reaches-spyc)).
`.` and `^a .` open the entry's and the active tab's menus from the keyboard.

**Capture costs your terminal's native click-drag selection while it's on** —
inherent, not a spyc choice: the terminal can't both report the drag and handle
it. `Shift` is the per-drag bypass; `:mouse off` gives it back immediately with
no restart and survives a config reload; `:mouse auto` returns to following the
config; `capture = false` turns it off permanently. `^a u` quick-select and `y`
in the pager are the mouse-free yank paths.

| Command | Does |
|-----|--------|
| `:mouse on` / `off` | Turn reporting on/off for this session |
| `:mouse auto` | Follow `[mouse] capture` again |

Config: `[mouse] capture`, `scroll_lines`, `pane_scroll_lines`,
`pane_scroll_view`, `invert_scroll` — see
[CONFIGURATION.md](config/mouse.md#mouse--mouse).
