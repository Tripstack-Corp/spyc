# Shell and the command line

Part of spyc's [feature reference](../../FEATURES.md). Running commands from spyc, a Makefile's targets, the `:` command line, taking your shell to where you quit, commands left running in the background, and where spyc's own stderr goes.

## Shell integration

Three modes of running commands, each for a different use case:

- **!** captured — run a command and stream output into the pager in
  real-time with an hourglass timer. Stderr is merged so build
  progress, errors, and output all appear together. `%` expands to
  the current selection, relative to the column's directory where the
  command runs, so `./%` runs the selected script; anything outside
  stays absolute, and a name starting with `-` gets a `./`. `%%` is a
  literal `%`, so `!printf '%%s\n' %` prints each selected name. `Tab`
  completes a path escaped, as a shell's own completion does
  (`q3\ notes.txt`), here and in `;`, `:!` and `:;`, so a name holding
  spaces or shell characters stays one word. `^C`
  interrupts; `^\` hard-kills; `^Z` sends the task to the background,
  where it keeps capturing its output (resume with `:fg` -- see
  Background tasks). `^C` or `^\` while the command's jar is still
  starting cancels it: it never runs. When the command ends, the pager's
  title and its `[EOF]` line say how: `exit N`, or `signal N` when a
  signal ended it.
  On Linux, a command run without a jar names the signal instead, as the
  system words it (`Killed`, `Segmentation fault`).
  A command in a jar can end with no exit to show: `exit unknown` when
  its jar couldn't learn how it ended, `jar lost` when its jar went, and
  `detached` or `not started` as a tab says them. A task `spyc -r`
  restores says `jar unreachable` when its jar can't be found or reached
  and nothing shows that it ended, as when a logout has emptied the jars'
  directory: its program may still run there. A `detached` one says why,
  as in `detached: its jar refused this spyc`, and a command that ends in
  either of these stays in the background tasks. The title's glyph is
  `✓` for `exit 0`, `✗` for any other code or a signal, and `?` when
  there's no exit to judge by: never a number, never success.
- **!!** — repeat the last captured command.
- **!?** — history editor popup. Opens instantly (no Enter needed).
  Also reachable mid-prompt in a `!` or `;` prompt: after `Esc` puts the
  line editor in Normal mode (e.g. you pressed `Esc k` to browse history),
  `?` (or `Space`) opens the same viewer — not just `!?` from a fresh
  prompt. In `J`'s prompt they open the jump history, and in the `:`
  prompt this editor over the `:` commands you've run, where `Enter`
  runs the line as a `:` command; other prompts open nothing.
  Defaults to Normal mode — `j`/`k`/`G`/`gg` navigate, `/` search
  with `n`/`N` to jump between matches, `:N` jumps to entry N.
  Press `i` to vi-edit the highlighted command in-place.
  `Enter` executes the (possibly edited) command, `Ctrl+D` deletes
  an entry, `Esc`/`q` closes.
- **;** foreground — run an interactive command (top, vim, htop, less)
  in a top-overlay pty that replaces the file listing while the bottom
  pane stays visible. **`^a-j` / `^a-k` flip focus between the overlay
  and the bottom pane** so you can `;less docs/architecture.md`, pop
  down to claude, do work, and pop back up to scroll the doc — all
  without quitting the subprocess. The unfocused side dims; the focus
  flash says `focus: overlay` or `focus: <tab label>`.
- **$** shell — drop into `$SHELL` in the current directory. It opens with a
  reverse-video `spyc subshell — exit or ^D to return` line, sets the window
  title, and exports `SPYC_SUBSHELL=1`. The line scrolls away with the
  shell's output; for a marker on every prompt, add one line to your shell's
  rc file:

  ```sh
  [[ -n $SPYC_SUBSHELL ]] && PROMPT="[spyc] $PROMPT"   # zsh
  [[ -n $SPYC_SUBSHELL ]] && PS1="[spyc] $PS1"         # bash
  ```

  spyc doesn't keep a screen row for a marker, because every program the
  subshell runs (`less`, `man`, `clear`) would then draw inside what's left.
  A spyc launched with `SPYC_SUBSHELL` already set flashes a warning instead
  of letting you get lost two subshells deep.
  Type once its prompt shows: what you type or paste right behind `$`, before
  the shell has the terminal, doesn't reach it.
- **`^Z` in a program on spyc's screen** (the editor, a key bound to a
  `unix` command) doesn't put it aside: spyc has nowhere to keep it, so it
  continues the program at once, and vim redraws and carries on. So does
  helix, and a pager behind a pipeline or `git`. Inside the `$` subshell,
  `^Z` stops the subshell's own jobs as usual, and `stty tostop` stops a
  background job that writes to the screen.

All three modes run the command in your `$SHELL` as an interactive
shell would, so aliases, functions, and rc-file PATH entries from
`.zshrc` / `.bashrc` work the same way they do in a regular terminal
tab (zsh, bash, fish and ksh; a POSIX `sh` or `dash` reads no rc file
that way, so it just runs the command).

The shell prompt uses a vi-mode line editor with persistent history
(shared across sessions), so you get `h/l/w/b/0/$` motion, `x/D/C`
editing, `r` and a character to replace the one under the cursor, `s` to
delete it and type in its place, `~` to change its case, operator+motion
(`dw`, `cw`, `db`, `d$`, `dd`, `cc`, etc.), and `i/a/I/A` mode switching —
all within the one-line prompt.
`j`/`k` in normal mode cycle through history without leaving normal
mode. Ctrl+J inserts a newline in the pane (for Claude CLI
multi-line input).

Pane command prompts (`^a c`) have their own dedicated history,
separate from shell commands — so Up/Down shows `claude`, `zsh`,
`bash` instead of mixed shell commands. The follow-up "pane cwd:"
prompt keeps a *separate* history again, so Up/Down there recalls
previously-used working directories without mixing them into the
command list. History is de-duplicated (most recent use moves to the
end).

## Make targets

**`Space m`** opens the make menu: the targets of the Makefile under the
cursor, or else of the one in the column's directory (`GNUmakefile`,
`makefile`, `Makefile`, in the order make looks). A right-click on a
Makefile, or `.` on it, offers the same as its menu's first row,
`make target …`. Each row shows the command that runs it, `:make <target>`,
and the label the Makefile gives it: the `## text` at the end of the rule's
line (the `make help` idiom), or else the comment line directly above the
rule. The default goal's label ends in `(default)`, and `.PHONY` targets come
first. A label and a target's name are the Makefile's own text, so a long one
is cut, with a count of what was cut, and a control or invisible character in
it shows escaped (`\u{202e}`): in the menu, in the prompt row a click names
it in, and in the title of the capture's pager. The target runs by its name as
the Makefile gives it.

Click a row, or pick it with the arrows and `Enter`, and the target runs as a
`!` capture from the Makefile's directory: the live pager, `^C`, `^Z` to the
background, `:fg` and the task viewer all work as they do for `!`, and the
prompt row names the `:make <target>` that does the same. A Makefile that
make wouldn't pick on its own (a `Makefile` beside a `GNUmakefile`) runs with
`-f`, and its rows say so: `:make -f Makefile <target>`. A target name is the
Makefile's text, so it is quoted for the shell as one word.

Type to filter the menu: every character but `?` goes to a filter the title
shows (`make · Makefile · che`), and the menu keeps only the targets whose
name it matches, as the list's `=` filter matches a name (a substring in any
case; `*`, `[…]` and a leading `^` or trailing `$` work as there). The
highlight sits on the first match, so `Enter` right after typing runs it, and
the arrows move among the matches. `Backspace` takes a character off, `Esc`
clears the filter, and a second `Esc` closes the menu. The filter searches
every target, the ones a long list left off the screen too; when it matches
none, the menu says `make: no target matches "…"`. `?` still opens the key
reference, since no target name holds one.

- **`:make <target>`** runs a target of the column's directory's Makefile
  directly; a bare **`:make`** opens the menu. Each word after `:make` is
  its own argument, as at a shell: `:make fmt lint` runs both targets, and
  `:make check V=1` passes `V` to make. Every word is quoted for the shell,
  so one holding `;`, a backtick or `$(` reaches make as it is, and nothing
  else runs.
- The menu lists targets a user can type: no pattern rules (`%`), no names
  holding a `$(…)` reference, no `.`-led special targets. A Makefile that
  names none shows `make: no explicit targets`.
- Reading the Makefile runs nothing. spyc parses it rather than asking
  `make -p`, which would run every `$(shell …)` it holds, and follows an
  `include` only when its path is written out, exists, and stays inside the
  repository (or the Makefile's directory outside one).
- A list taller than the screen ends in `… N more: :make <target>`: the
  rest are a filter or a typed `:make` away.
- Inside an archive (`Enter` on a zip or tarball) a Makefile is a member,
  not something make can run, so `Space m` and `:make` are refused there.

## Command line

**`:`** opens a vim-style command prompt with vi editing and history:

- **`:cd <path>`** — change directory (`~` and `$VAR` expanded, a relative path
  starts from the column's directory, bare `:cd` goes home)
- **`:sort <mode>`** — sort listing by `name`, `size`, `mtime`, or `ext`
  (persists across chdir), the cursor staying on its file; **`:sort reverse`**
  toggles reverse order
- **`:marks`** — show all marks in a pager popup
- **`:set key=value`** — runtime settings: `:set sort=mtime`, and
  `:set flags=auto|short|full` for how the status bar writes its state
- **`:bprev`** / **`:bnext`** — navigate pager buffer history (also `[b`/`]b` in pager)
- **`:mouse on|off|auto`** — turn mouse reporting on or off for this session,
  no restart; `auto` follows `[mouse] capture` again. What the mouse does:
  [Mouse](mouse.md).
- **`:limit <glob>`** — temporary filter (e.g. `:limit *.rs`,
  which finds an executable `foo.rs` too)
- **`:limit !`** — show only picked files
- **`:limit git`** / **`:limit g`** — show only files in `git status`
- **`:limit h`** / **`:limit harpoon`** — show only harpoon entries
- **`:limit`** — clear filter
- **`:!<cmd>`** — captured shell command (same as `!`)
- **`:!!`** — repeat last captured command
- **`:;<cmd>`** — foreground shell command (same as `;`)
- **`:fg`** / **`:fg N`** — resume a backgrounded task (see Background tasks)
- **`:pause`** / **`:pause N`** — pause a backgrounded task (`SIGSTOP`)
- **`:resume`** / **`:resume N`** — resume a paused task (`SIGCONT`)
- **`:grep <pattern>`** — project-wide content search with ripgrep's
  matcher, built in. Walks the
  focused commander's worktree root (its repo root, else
  `PROJECT_HOME`, else current dir) honouring `.gitignore`, smart-case
  by default. Results stream into a pager as `path:line:col: text`.
  Capped at 5000 matches; refine the pattern if you hit it. Power users: `! rg foo`
  still works for ripgrep's full flag surface.
- **`:stderr`** — what spyc's own stderr received this run, in the pager
  (see spyc's stderr, below)
- **`:events`** / **`:log`** — the session's event log (see below)
- **`:q`** / **`:quit`** — quit, ending the tabs, the background tasks and
  a running `!` command

The `:` prompt keeps a history of its own, separate from the shell's:
Up/Down cycle through previous `:` commands, and `Esc Space` (or `Esc ?`)
lists them in the history editor described under `!?`, where `Enter` runs
the chosen line as a `:` command and `Ctrl+D` deletes it.

**`spyc -c <cmd>`** runs a `:` command from the shell once spyc is up:
after `init.lua` loads, a `-r` session is picked, and any startup question is
answered. Repeatable, run in order, the `:` optional
(`spyc -c "sort mtime" -c "limit *.rs"`).

## `cd` to where you quit

**`spyc --cwd-file <path>`** writes the directory you were browsing to
`<path>` when you quit (`Q`, `ZZ` or `:q`), so a shell function can `cd`
there once spyc exits. A detach (`^d` or `^D`) writes nothing, since spyc hasn't
quit: your shell gets its prompt back in the directory it was in. Without the flag, `$SPYC_CWD_FILE` names the file; the
flag wins when both are set, and a relative path is taken from the directory
spyc started in.

The directory is the focused column's, in the project in view. Inside an
archive it's the directory holding the archive, since there's no directory to
`cd` into within one. The file holds the path alone, with no newline, and is
replaced in one step, so it's never read half-written. If spyc can't write it,
the line spyc prints on exit says why, and the quit goes ahead.

A function for `~/.zshrc` or `~/.bashrc`. Named `spyc`, it wraps every launch,
and keeps spyc's exit status:

```sh
spyc() {
  local tmp dir rc
  tmp="$(mktemp)" || return
  command spyc --cwd-file "$tmp" "$@"
  rc=$?
  dir="$(cat -- "$tmp")"
  rm -f -- "$tmp"
  if [ -n "$dir" ] && [ "$dir" != "$PWD" ]; then
    cd -- "$dir" || return
  fi
  return "$rc"
}
```

## Background tasks

Long-running captured commands (`!cargo test`, `!find ...`) don't have
to lock you out of spyc. With jars on, a capture's program runs in a jar, as
a tab's does
([Tabs in jars](pane.md#tabs-in-jars)): it outlives spyc, and the jar keeps
what it printed until a spyc reads it. With no spyc running, a capture that
has printed more than its jar holds (4 MB) waits to print more until a spyc
comes back, rather than lose the start of its output. After a crash,
`spyc -r` brings back each capture or background task still in its jar as
a background task, with what it printed meanwhile; `:fg` shows it. A
capture running across `^d` or `:upgrade` comes back the same way, as a
background task with the last 4 MB of its output: what it printed before
that is in no file the new spyc reads. Without jars, `^d` is refused while
a capture runs, as it is for a tab.

- **^Z** while a `!` capture pager is open sends the task to the
  background, where spyc keeps capturing its output (the latest 1 MB of
  it). Tasks render in the pane divider,
  right-aligned, in a distinct colour family from pane tabs:
  `[N+]` running with new output (teal), `[N●]` running quiescent
  (blue), `[N✓]` exited cleanly (green), `[N✗]` a non-zero exit or a
  signal (red), `[N?]` no exit to judge by, its jar having lost it or
  never learned it (lavender). When the pane is hidden, falls back to a status-bar
  `bg:N●` suffix, N running, then the finished ones by how they ended:
  `bg:0●2✓1✗1?` is two that exited cleanly, one that failed and one with
  no exit to judge by (a count of 0 is left out). The activity monitor
  (`:activity`) counts them the same way. A click on the tags (or on `bg:`) opens the task
  viewer, as `gB` does; a right-click lists each task with the `:fg N`
  that brings it back, and a click on one brings it back.
- **`:fg`** resumes the most-recently-backgrounded task; **`:fg N`**
  targets a specific task id. Still-running tasks come back as a
  streaming pager seeded with everything captured so far; already-
  exited tasks come back as a static pager titled with how the task
  ended, in a capture's words, and the time it ran.
- **Task viewer (peek mode).** `gB` from the file list opens the
  most-recent task in a peek view. `[t`/`]t` while in any pager
  cycles through bg tasks by id; `:task N` jumps to a specific task.
  While the task is running, the viewer auto-refreshes from the live
  buffer. On close, *exited* tasks are promoted: snapshot pushed to
  buffer history, task dropped from the bg list. Running tasks stay
  put -- you can come back via `gB` / `[t`.
- **`:exec`** runs the executable under the cursor the way `!./name`
  would: its output streams into the live pager, and `^Z` backgrounds
  it. A file without the executable bit is refused by name. A program
  that asks for input belongs in `;` instead.
- **`:pause`** / **`:pause N`** sends `SIGSTOP` to the task's
  process group, halting the whole subprocess tree (`make → cc →
  ld` all stop together). **`:resume`** / **`:resume N`** sends
  `SIGCONT`. Useful when switching networks, freeing CPU, or
  pausing an over-eager build to focus on something else. Inside
  the task viewer, **`S`** and **`C`** are the shorthand
  equivalents. Paused tasks render as `[N⏸]` in the divider;
  `:fg` on a paused task auto-resumes before re-attaching. A paused task
  brought back after a detach, an `:upgrade` or a crash is still paused
  and says so.
- A task that completes while in the background fires a flash:
  `task #N: cmd — exit 0 (43s)`, or `— signal 9`, `— exit unknown`,
  `— jar lost`, `— jar unreachable` as it ended.
- A task that reads `detached` or `jar unreachable` may still run in its
  jar, without this spyc. It stays in the list, when you view and close it
  too, and in the saved session, so `:upgrade` and `spyc -r` try to take it
  back. **`:resume`**, or **`C`** in its viewer, tries at once.
  **`:task-drop`** / **`:task-drop N`** takes a task that has ended or
  reads so out of the list; the program of one that reads so runs on, and
  `spyc --jars` lists its jar.
- A task whose jar didn't answer `spyc -r` isn't among the tasks. Session info
  (`Space s`) names it, and a later `spyc -r` of the session takes it back,
  even while this spyc runs.
- **`:task-to-pane`** / **`:task-to-pane N`** promotes a
  backgrounded task to a new pane tab. The process keeps running
  through the move, the tab opens showing what the task viewer
  showed, and a paused task resumes. Useful
  when an `!` task you started turns out to need persistent
  attention (a long-running `npm run dev`, a `cargo watch`, a
  `tail -F`) — promote it next to claude instead of shuttling
  through `:fg` / `^z`. A task that has exited can't be
  promoted; `:fg` shows its output instead. The tab keeps the
  task's `TERM=dumb`, so plain shells and colour output work but a
  full-screen program still won't.
- **`:pane-to-task [N]`** is the symmetric inverse — moves the active
  pane tab, or tab N, into the background-task list without killing the
  child, which carries on as the same process. The task's buffer
  starts empty, as after vim's `^z`: what was on screen isn't
  carried over. A tab suspended with `^z` stays stopped and becomes a
  paused task (`[N⏸]`), which `C` or `:resume` continues. Bring it
  back via `:fg` or `:task-to-pane`. A tab that has exited is closed
  instead, an `[exited ?]` one after asking, as `^a x` does.
- **Right-click** on a running capture opens its menu: background,
  interrupt and kill, each with its key. On the task viewer it offers
  what applies to the task on screen (foreground, pause or continue,
  interrupt, move to a pane tab, take back or drop a detached one, next and
  previous task, save, close),
  each with the key that does the same. See
  [Mouse](mouse.md#right-click-the-menu-of-whats-under-it).
- Quitting (`Q`, `ZZ`, `:q`, `spyc shutdown`) ends the tasks still
  running, one being taken back from its jar too, as it ends the tabs, and
  `spyc -r` brings none of them back but one the quit can't end: one that
  read `detached` or `jar unreachable`, or whose jar hadn't answered.
  The quit confirmation counts them alongside pane-tab processes. `^d`
  keeps them running.

## Environment variables

- **`:setenv NAME=VALUE`** sets a variable for every program the project in
  view starts from then on: tabs, `!` and `$` commands, the editor. Other
  projects don't get it, and it lasts until spyc exits. The value is
  everything after the first `=`. A bare `:setenv` prompts for
  `NAME=VALUE`. The status line, the [event log](#the-sessions-event-log) and
  the `:` line's history keep the variable's name without its value
  (`setenv NAME`, which Up still finds and which sets nothing until
  `=VALUE` is added), and the bare prompt's answer is
  kept in no history, so a plain `:setenv` writes its value to no file.
  A line mistyped, `:setnv NAME=VALUE` or `:setenv NAME VALUE`, is refused,
  and the status line and the event log name it without its value too. The
  `:` line's history keeps a `:setnv` line whole, for you to mend.
  A tab in a jar never gets `COLUMNS`, `LINES`, `NOTIFY_SOCKET`,
  `LISTEN_FDS`, `LISTEN_PID`, `LISTEN_FDNAMES` or `INVOCATION_ID`, set this
  way or not: they describe another terminal, or the service spyc runs in.
- **`:setenv -p NAME=VALUE`** also saves it with the project, so `spyc -r`
  gives it back before the project's tabs start. The session file holds the
  value as plain text, so keep tokens, keys and passwords out of `-p`. A
  later plain `:setenv` of the same name stops saving it.
- **`:unsetenv NAME`** takes back a variable `:setenv` set in this project.
- A program already running keeps the environment it started with: restart
  a tab (`^a R`) for it to see a change.
- spyc's own reads (`$EDITOR`, `$PAGER`, `$SHELL`, `$SPYC_PANE_CMD`) use the
  project in view's variables.

## spyc's stderr

Whatever spyc, or a program it starts, writes to stderr while spyc is on
screen goes to a log instead of over the frame: a library's warning, macOS's
`MallocStackLogging: can't turn off malloc stack logging…` as a pane starts,
a helper program's complaint.

- **`⚠N`** appears right after the pepper in the status bar while the log has
  lines you haven't seen (`⚠99+` past 99).
- **`:stderr`** opens the log in the pager, newest last, and clears the `⚠`.
  New lines appear in it while it's open. Clicking the `⚠` opens it too.
- The log is also a file, `~/.local/state/spyc/stderr/<pid>.log` (under
  `$XDG_STATE_HOME/spyc` when that's set), named in the pager's title.
  After `:upgrade` the new spyc writes on in the same file, after what the
  earlier one wrote, and `⚠N` and `:stderr` count only its own lines. On
  quit spyc prints its path if anything was written to it, and deletes it if
  not; old logs go after a week.
- A program that takes the terminal over (`$EDITOR`, `$PAGER`, the `$`
  subshell) writes its errors to the terminal as usual, and so does a spyc
  panic. What a harder crash prints on its way down is in the log afterwards.

## The session's event log

Every message the status line shows is kept, with its time, in the session's
event log, so one that went by before you could read it is still there. So is
each event of the session's life:

- spyc starting, and `:q` or `spyc shutdown` ending it;
- `^d` moving spyc into the session's own jar, and each terminal attaching
  (with its size) and detaching. A terminal you didn't detach says why it
  left: its connection closed, or it went silent past the jar's deadline, as
  a terminal can while the computer sleeps;
- `:upgrade`, and each tab's jar moving to the new build, or why it stays on
  its old one until the next spyc asks it again. A jar that took the new build
  and then says nothing is named too, and no other tab's jar is asked to move
  until it answers. If its connection is lost instead, the others stay on
  their old build until the next spyc asks them;
- a tab started, taken back from its jar after a restart, failing to start,
  or ending. A command that sets variables, `FOO=token claude`, is kept as
  `FOO=… claude`, as is a backgrounded `!` command's when it ends. Where spyc
  can't be sure where a value ends, as in quotes (`sh -c 'FOO=token claude'`),
  the rest of the command is left out too. A tab made
  of a task (`:task-to-pane`) is named by its program alone, and one whose
  command opens with a setting spyc can't tell from its program (`FOO=token; claude`)
  by the setting's name, `FOO=…`;
- the startup tabs a launch opens, or, restoring a session, each one it
  doesn't open;
- an agent connecting to spyc's tools or leaving them;
- an agent that needs you, finishes or fails;
- projects opened and closed, and config reloaded.

A command typed at `:` that spyc doesn't know is named without its settings'
values too (`unknown command: FOO=… make`, the `!` forgotten).

Hints about what you just did, such as where focus went, show on the status
line but aren't kept.

Each event says where it happened: its project, and the tab when a tab did
it, numbered as the pane's tab bar numbers it (`web tab 2`). What a tab does
shows that way on the status line too, so `web tab 2: claude finished` or
`web tab 2: [mcp] created worktree …` says which agent it was.

An error stays on the status line until it has been drawn once: a notice that
comes in the same moment is in `:events` alone.

- **`:events`** (or **`:log`**) opens the log in the pager, newest last: the
  time, where it happened, what happened (an error in red), then, dimmed, the
  ids to trace it by: the tab's `pane=` id (its `SPYC_PANE_ID`), the
  `project=` id, and for an agent's MCP call its `conn=` number, as
  `:activity dump` lists it. New events appear in it while it's open, and `/`
  searches it, ids included.
- **`spyc events [NAME]`** prints a session's log from a shell, as `:events`
  shows it, without attaching. With no name it takes the one session running,
  or lists every session with a log, newest first, and asks which. `-n N`
  prints only the last N lines, and `-f` goes on printing what comes after.
- The log belongs to the session. It's also a file,
  `~/.local/state/spyc/events/<SESSION>.log` (under `$XDG_STATE_HOME/spyc`
  when that's set), so it survives a crash, `^d` and `:upgrade`: the next
  spyc on the session shows what came before. `:name` takes it along to the
  new name; where another running session went by the old name too, only this
  session's own events go, and after a `^d` or a `spyc -r` only those since it
  came back. When both of them had ended, the first to come back takes along the
  old events of both. A file past 1 MB keeps its newer half.
