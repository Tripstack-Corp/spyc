# Shell and the command line

Part of spyc's [feature reference](../../FEATURES.md). Running commands from spyc, a Makefile's targets, the `:` command line, taking your shell to where you quit, commands left running in the background, and where spyc's own stderr goes.

This page is about running commands without leaving spyc, and about spyc's own `:`
commands.

A few words to know first:

- A **capture** is a command you run with `!`. spyc shows its output as it arrives.
- A **background task** is a capture that you sent to the background with `^Z`.
- The **pager** is spyc's built-in viewer. [The pager](pager.md) has its keys.
- The **pane** is the terminal in the lower part of the screen, with a tab for each
  program.
- A **jar** is a small process that holds one program, so the program runs on if spyc
  crashes or you detach ([Tabs in jars](pane.md#tabs-in-jars)). Each `!` command has one,
  unless jars are turned off.
- To **detach**, press `^d` twice in the file list. Your terminal is free, and spyc and its
  programs run on. `spyc attach` comes back
  ([Detaching](projects.md#detaching-and-attaching)).
- **`spyc -r`** brings back a session you quit, or one that crashed. **`:upgrade`** moves a
  running session to a newer spyc.

Other words are in the [glossary](../GLOSSARY.md). `^C` means `Ctrl+C`, and so on. `^a` begins
the pane's keys: `^a j` is `^a` and then `j`.

## Shell integration

There are three ways to run a command from the file list:

| Key | Use it for |
|---|---|
| `!` | A command whose output you want to read, such as a build. It opens in the pager |
| `;` | A program that needs the screen, such as `htop`, `vim` or `less`. It takes the place of the file list, and the pane stays in sight |
| `$` | A shell of your own over the whole screen |

All three use your `$SHELL` as a new terminal tab would. So your aliases, functions and
`PATH` from `.zshrc` or `.bashrc` work, with zsh, bash, fish and ksh. A plain `sh` or `dash`
reads no such file, and just runs the command.

They run in the directory of the column you are in.

### Name the selected files with `%`

In a command, `%` stands for the files you picked, or the one under the cursor.

- A name is relative to the directory the command runs in, so `./%` runs the selected
  script. A file elsewhere gets its absolute path.
- A name that starts with `-` gets a `./` before it, so it isn't taken for an option.
- `%%` is a plain `%`. So `!printf '%%s\n' %` prints each selected name.

`Tab` completes a path in `!`, `;`, `:!` and `:;`, in the last two once the line has a
space. It escapes spaces and special characters as your shell does (`q3\ notes.txt`), so the
name stays one word.

### Run a command and read its output: `!`

The pager opens at once, with a timer. Errors and normal output show together, in the
order they come. The pager follows the output. When the command ends, you can scroll and
search as in any file, and `q` closes it.

Until then, the command gets every key you type, so you can answer a question it asks. Only
these three are spyc's:

| Key | What it does |
|---|---|
| `^C` | Interrupts the command |
| `^\` | Kills it |
| `^Z` | Sends it to the [background](#background-tasks), where it runs on. `:fg` brings it back |

If you press `^C` or `^\` while the command's jar is still starting, the command doesn't run,
or is ended at once.

When the command ends, the title says how: `✓` for `exit 0`, `✗` for another exit code or a
signal, and `?` when nobody knows. The last line says it too, such as `[EOF — exit 0]` or
`signal 9`, unless you killed the command: then the title says `interrupted`.

These endings have no exit code to show. They come with `?`, never as a success:

| Words | What they mean |
|---|---|
| `exit unknown` | Its jar couldn't learn how it ended |
| `jar lost` | Its jar went away |
| `not started` | It never ran |
| `detached` | It runs on in its jar without this spyc. The reason follows, as in `detached: its program is running in another spyc` |
| `jar unreachable` | `spyc -r` can't find or reach its jar, and nothing shows that it ended. This can follow a logout that emptied the jars' directory. It may still run |

A command that reads `detached` or `jar unreachable` stays in the background tasks, where
you can [take it back](#a-task-that-spyc-lost-touch-with).

### Run it again, or change it first

- **`!!`** and then `Enter` runs the last `!` command of this run of spyc again, with `%` as
  the files selected now. You can't change it first. For that, use `!?`.
- **`!?`** opens the history of your commands at once.

In the history, `j`, `k`, `gg` and `G` move. `/` searches, with `n` and `N` for the next
match and the previous one. `:12` goes to entry 12. `i` edits the command, `Enter` runs it
as a `!` command, `Ctrl+D` deletes the entry, and `Esc` closes the history.

You can open the history from a prompt you have begun, too. Press `Esc`, then `?` or
`Space`. In a `!` or `;` prompt that opens the commands, in the prompt of `J`, which jumps
to a path, the places you jumped to, and in the `:` prompt the `:` commands. Other prompts
have none.

### Run a program that needs the screen: `;`

`;less docs/architecture.md` opens the file above the pane. `^a j` moves the keyboard to
the pane and `^a k` back, so you can read, talk to an agent and read on without closing
`less`. The side without the keyboard is dimmed. spyc says `focus: overlay` or
`focus: <tab label>` as you move. When the program ends, its last screen stays until you
press a key.

### Run the program under the cursor: `:exec`

**`:exec`** runs the executable under the cursor, as `!./name` would. spyc refuses a file
without the executable bit. For a program that needs the whole screen, use `;`.

### Open a shell: `$`

`$` opens your shell in the current directory. `exit` or `^D` brings you back. It starts with
the line `spyc subshell — exit or ^D to return` and sets the window's title. That line
scrolls away. For a reminder in every prompt, add one of these to your shell's own file:

```sh
[[ -n $SPYC_SUBSHELL ]] && PROMPT="[spyc] $PROMPT"   # zsh
[[ -n $SPYC_SUBSHELL ]] && PS1="[spyc] $PS1"         # bash
```

spyc sets `SPYC_SUBSHELL=1` there. If you start a second spyc in that shell, it warns you.

Wait for the shell's prompt before you type. What you type or paste right behind `$` is
lost. spyc keeps no line of the screen for a reminder, since `less`, `man` and `clear` would
then have a smaller screen to draw in.

### When a shell's tab ends

A tab that runs `bash`, `zsh` or `fish` ends as a terminal window that you close does. That
holds for `^a x`, `^a R`, `:q`, a closed project and `spyc shutdown`, and for a tab on another
host.

- The shell saves its history and tells its background jobs to end.
- A job you began with `nohup`, or let go of with `disown`, goes on. spyc doesn't list it.
- A program inside `$(…)`, as in `x=$(server)`, is asked to end too. The rare one that ignores
  both a closed terminal and a request to end can go on as well.
- If you have a program in front of the shell, spyc ends both, so a server that ignores a
  closed terminal doesn't run on unseen. The shell can't save its history then, and an editor
  in front can't save its work. End the program first to keep them.
- On another host that takes more than about a tenth of a second to answer, spyc can't tell
  in time what is in front. It ends the shell as it ends any program: the history is
  lost, and its background jobs run on.
- A shell that isn't done after a quarter of a second is killed, as any program is. One you
  moved to the tasks and paused is woken first, so it saves its history too.

spyc knows such a tab by its command: `zsh`, `bash -l` and the like. A shell that you reach
another way, such as with `sudo -s`, ends as any other program does.

### `^Z` in a program on spyc's screen

Your editor takes the whole screen, and so does a command you bound to a key with
[`unix`](../config/keymap.md). spyc has nowhere to put them aside. So when you press `^Z`, the
program goes on at once, and vim or Helix redraws. A `less` at the end of a pipeline, or that
`git` started, does the same.

In the `$` shell, `^Z` stops the shell's own jobs as usual. If a background job there writes
over your screen, `stty tostop` makes such jobs stop instead.

### Edit a line

The prompt edits as vi does, on one line. It starts ready to type. `Esc` goes to Normal
mode, where these keys work:

- **Move:** `h`, `l`, `w`, `b`, `0` and `$`
- **Change:** `x`, `D`, `C`, `r` and a character, `s`, and `~` for upper or lower case
- **Change with a motion:** `dw`, `cw`, `db`, `d$`, `dd`, `cc` and so on
- **Type again:** `i`, `a`, `I` and `A`
- **Older and newer commands:** `k` and `j`. `Up` and `Down` do it in either mode. What
  you change on an older command is there when you come back to it, until you run a command
  or leave the prompt. The history itself keeps the command as you ran it

spyc keeps the history for your next sessions. A command you use again moves to the end
instead of appearing twice. The pane's prompts have histories of their own, so your shell
commands don't mix with them: one for the command of a new tab, and one for its directory,
which only `^a C` asks for.

## Make targets

**`Space m`** lists the targets of a Makefile. Click one, or go to it with the arrows and
press `Enter`, to run it.

It takes the Makefile under the cursor, or else the one in the column's directory. Of
several there, it takes the one make would: `GNUmakefile`, then `makefile`, then `Makefile`.
On a Makefile, a right-click or `.` offers `make target …` first.

The target runs as a `!` command in the Makefile's directory, so `^C`, `^Z` and `:fg` work
as they do there. The prompt row shows the `:make <target>` that does the same.

### What the menu shows

Each row has the command that runs the target, and its label from the Makefile: the
`## text` at the end of the rule's line, or else the first line of the comment directly
above it. The default target's label ends in `(default)`. `.PHONY` targets come first.

The menu leaves out what you couldn't type: pattern rules (`%`), names with a `$(…)` in
them, and special targets that start with a dot. If there are none left, it says
`make: no explicit targets`. When the list is taller than the screen, it ends in
`… N more: :make <target>`.

Type to filter the list by name, as [`=`](browsing.md#ignore-masks--filtering) does in the
file list. The title shows what you typed (`make · Makefile · che`), and the first match is
highlighted, so `Enter` runs it. The filter looks through every target, those off the
screen too. `Backspace` takes a character off. `Esc` clears the filter, and a second `Esc`
closes the menu. With no match it says `make: no target matches "…"`. `?` opens the key
reference, as elsewhere.

### `:make`

- **`:make <target>`** runs a target of the Makefile in the column's directory. **`:make`**
  alone opens the menu.
- Each word is an argument of its own. `:make fmt lint` runs both targets, and
  `:make check V=1` gives `V` to make.
- spyc quotes each word for the shell. A `;`, a backtick or a `$(` in it reaches make as it
  is, and nothing else runs.

If make wouldn't pick the Makefile by itself, such as a `Makefile` beside a `GNUmakefile`,
the menu runs it with `-f`, and its rows show what to type: `:make -f Makefile <target>`.

### Is it safe to look?

Yes. To list the targets, spyc only reads the Makefile, and runs nothing in it. `make -p`
would run every `$(shell …)`. spyc follows an `include` only if its path is written out,
exists and is inside the repository. Outside a repository, it must be inside the Makefile's
directory.

A name or label is the Makefile's own text. spyc cuts a long one and says how much it cut.
A control character or an invisible one shows as a code such as `\u{202e}`, and the target
still runs by its real name.

Inside an archive, `Space m` and `:make` don't work, since make can't run there.

## Command line

**`:`** opens the prompt for spyc's own commands. It edits as the [shell
prompt](#edit-a-line) does, with a history of its own: `Up` and `Down` step through it, and
`Esc Space` or `Esc ?` lists it. In the list, `Enter` runs the line and `Ctrl+D` deletes it.

**Go somewhere and arrange the list**

- **`:cd <path>`** changes directory. `~` and `$VAR` work, and a relative path starts from
  the column's directory. `:cd` alone goes home. `:cd <host>:<path>` shows a folder
  [on another host](pane.md#folders-on-a-host). While the list is there, a path is that
  host's, and one with a colon in front, `:cd :~/src`, is this machine's.
- **`:sort <mode>`** sorts by `name`, `size`, `mtime` or `ext`. The order stays when you
  change directory, and the cursor stays on its file. **`:sort reverse`** turns it round, or
  back.
- **`:limit <text>`** is the [`=` filter](browsing.md#ignore-masks--filtering), such as
  `:limit *.rs`. **`:limit !`** shows only picks, **`:limit git`** or `:limit g` only what
  `git status` lists, and **`:limit h`** or `:limit harpoon` only the files you pinned with
  [harpoon](browsing.md#harpoon--pinned-working-set). **`:limit`** alone clears it.
- **`:marks`** lists your marks, one on a host as `host:/path`.

**Search and read**

- **`:grep <pattern>`** searches the text of files, as ripgrep does, and lists
  `path:line:col: text` as it finds them. It looks through the column's worktree, or else
  `PROJECT_HOME`, or else the current directory. It leaves out what `.gitignore` names. The
  pattern is a regular expression, and ignores case unless it holds a capital. It
  stops at 5,000 matches, so make the pattern narrower if you reach that. It passes over
  files that [aren't on your Mac](browsing.md#files-that-arent-on-your-mac), and then the
  title and the last line say how many. If you have
  ripgrep installed, `! rg foo` gives you all its options.
- **`:bprev`** opens the last pager you closed, and **`:bnext`** goes forward again while one
  is open. In the pager itself, use `[b` and `]b`.
- **`:stderr`** shows [spyc's own errors](#spycs-stderr).
- **`:events`** or **`:log`** shows [what happened in the session](#the-sessions-event-log).

**Run and manage commands**

- **`:!<cmd>`** is `!`, **`:!!`** repeats the last one, and **`:;<cmd>`** is `;`.
- **`:fg`**, **`:pause`** and **`:resume`** act on the newest [background
  task](#background-tasks), or on task 2 with `:fg 2`.

**Settings and quitting**

- **`:set key=value`** has two settings: `:set sort=mtime`, and `:set flags=auto|short|full`
  for how the status bar writes its state.
- **`:mouse on|off|auto`** turns the mouse on or off for this session. `auto` goes back to
  what `[mouse] capture` says ([Mouse](mouse.md)).
- **`:q`** or **`:quit`** quits, and ends the tabs, the background tasks and a running `!`
  command.

### Run a `:` command as spyc starts

`spyc -c <cmd>` starts spyc and runs a `:` command in it. Give `-c` more than once to run
several, in order. You may leave out the `:`.

```sh
spyc -c "sort mtime" -c "limit *.rs"
```

They run after your `init.lua` has loaded, you have picked a session for `-r`, and you have
answered any question spyc asks at the start.

## `cd` to where you quit

When you quit spyc, your shell is still in the directory you started from. This function
takes it to where you were browsing. Put it in `~/.zshrc` or `~/.bashrc`. It is named `spyc`,
so it wraps every launch, and it keeps spyc's exit status:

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

It uses **`spyc --cwd-file <path>`**, which writes the directory to that file when you quit
with `Q`, `ZZ` or `:q`.

- The directory is that of the column you are in, in the project in view. In an archive, it
  is the directory that holds the archive.
- A session you came back to with `spyc attach` writes it too, for the shell you attached
  from.
- Detaching with `^d`, or `^D` with Shift, writes nothing, since spyc hasn't quit. Your shell
  stays where it was.
- `$SPYC_CWD_FILE` can name the file too. The flag wins over it. A relative path starts from
  the directory you started spyc in.
- The file holds only the path, with no newline. spyc replaces it in one step, so nothing
  reads half a path. If spyc can't write it, it quits all the same and prints why.

## Background tasks

A long `!` command, such as `!cargo test`, needn't keep you waiting. Press **`^Z`** and it
runs on in the background while you do something else. **`:fg`** brings the newest one back,
and `:fg 2` task 2.

spyc keeps the latest 1 MB of a task's output. When a task ends, spyc says so, with how it
ended and how long it took: `task #N: cmd — exit 0 (43s)`.

### See how they are doing

Each task has a tag at the right of the divider, the line above the pane:

| Tag | What it means |
|---|---|
| `[N+]`, teal | It runs, and has printed something new |
| `[N●]`, blue | It runs, with nothing new |
| `[N⏸]` | It is paused |
| `[N✓]`, green | It ended well |
| `[N✗]`, red | It failed, or a signal ended it |
| `[N?]`, lavender | There is no exit to judge by. A `detached` or `jar unreachable` one may still run |

In a project with no tabs, the status bar shows them instead. `bg:0●2✓1✗1?` is none
running, two that ended well, one that failed and one with no exit to judge by. A count of 0
is left out, but for the running ones. The activity monitor (`:activity`) counts them the
same way. If the project has tabs but the pane is hidden, no tag shows.

Click the tags, or `bg:`, to look at the newest task. Right-click to list them all, and click
one there to bring it back.

### Look at a task, or bring it back

- **To look at a task,** press **`gB`** in the file list. This opens the *task viewer* on the
  newest one. The task stays in the background, and the viewer follows its output. `q` closes
  it. In any pager, `[t` and `]t` go to the previous and the next task, and `:task 2` in the
  file list opens task 2.
- **To bring a task back,** type **`:fg`** in the file list. It is then an ordinary `!`
  command again: it gets your keys, and leaves the list of tasks. If it has ended, `:fg` shows
  its output, with how it ended and its time in the title.
  If spyc asks you something while a command is in front, the question shows at the bottom of
  the screen, over the command's. What you typed before it showed goes to the command. The
  next key, or a click on the question's `y` or `n`, answers it. Then the command gets your
  keys again. A Lua script's `keep waiting?` is the one that waits until the command ends.

When you close the viewer, a task that still runs stays in the list. One that has ended
leaves it, and its output goes to the [pager's history](pager.md#pager-buffer-history).

### Pause a task

**`:pause`** stops a task and **`:resume`** lets it go on. In the task viewer, `S` and `C` do
the same. A single command stops with all it started, such as `make` with the compiler and
the linker. In a line that joins several, such as `a && b`, the one that runs stops, and the
next starts only once you let the task go on and that one has ended. Use
it to free the CPU for a while, or while you change networks. `:fg` on a
paused task lets it go on too. One you get back after a detach, an `:upgrade` or a crash is
still paused, and says so.

What a line starts in the background with `&` can go on. And if spyc was updated while a task
ran, `a` in `a && b` can go on too until spyc has moved the task to the new version, which it
does as it next starts.

### Move a task to a tab, or a tab to the tasks

- **`:task-to-pane`** makes the newest task a tab of the pane, and `:task-to-pane 2` task 2.
  Use it when a command turns out to need watching, such as `npm run dev`, `cargo watch` or
  `tail -F`. The program runs on, the tab opens with what the viewer showed, and a paused
  task goes on. A `!` command runs with `TERM=dumb`, and the tab keeps that. So shells and
  coloured output work, but a full-screen program doesn't. A task that has ended can't move:
  `:fg` shows its output.
- **`:pane-to-task`** does the reverse, for the tab in view or tab N. The program runs on as
  the same process. The task starts with no output, since what was on the screen isn't
  carried over. Made a tab again, it shows that screen, with what was printed since. A tab you suspended with `^Z` becomes a paused task. A tab that has exited
  is closed instead. One marked `?`, whose program may still run, is closed after a
  question, as with `^a x`. Made a tab again, it is still the tab its agent knows: the
  agent's reports and posts reach it, and what it claimed is its own. It keeps its
  directory and its agent's conversation too, for `^a R` and a restore. If a Claude hasn't
  been given its `/resume` yet ([Projects](projects.md)), spyc types nothing into the
  task, and gives it the `/resume` once it is a tab again.

  A tab that comes back from the tasks is the same tab to its agent, wherever you make it a
  tab: its reports set the tab's dot again, and the files it claimed are still its own. While
  it is a task it has no dot, so you don't see that it asks you something. spyc keeps what it
  reports, and the dot is red once it is a tab again and still waits. The files stay claimed
  until the program ends.

  If another spyc takes the session over while the agent is a task (`^d`, `:upgrade`,
  `spyc -r`), the agent isn't known as the tab's any more, and its claims are let go. Make
  the task a tab and restart it with `^a R`. It then claims its files again itself.

### Use the mouse

Right-click a running capture to send it to the background, interrupt it or kill it. In the
task viewer, the menu has what applies to that task: foreground, pause or continue,
interrupt, move to a tab, take back or drop a detached one, the next and previous task, save
and close. Each row shows the key or command that does the same
([Mouse](mouse.md#right-click-the-menu-of-whats-under-it)).

### When you quit, detach or crash

- **Quitting** (`Q`, `ZZ`, `:q` or `spyc shutdown`) ends the tasks that run, as it ends the
  tabs, and one being taken back from its jar too. spyc counts them with the tabs' programs
  when it asks. `spyc -r` doesn't bring them back, except those that a quit can't end: one
  that read `detached` or `jar unreachable`, or whose jar hadn't answered.
- **Detaching** with `^d` keeps them running. While a `!` command is on the screen it gets
  the `^d`, so press `^Z` first.
- **After a crash,** `spyc -r` brings back each `!` command that is still in its jar as a
  background task. `:fg` shows it.

A `!` command runs in a jar, as a tab does. While no spyc runs, the jar keeps what it prints.
Once that is over 4 MB, the command waits until a spyc comes back. What you get back after a
crash, an `:upgrade` or the first `^d` after a start is the latest 1 MB, and the output before that
isn't kept.

### A task that spyc lost touch with

A task that reads `detached` or `jar unreachable` may still run in its jar. It stays in the
list, even when you view and close it, and in the saved session. So `:upgrade` and `spyc -r`
try to take it back.

- **`:resume`**, or **`C`** in its viewer, tries at once.
- **`:task-drop`** takes it out of the list, or task N with `:task-drop N`. Its program runs
  on, and `spyc --jars` lists its jar. This works for a task that has ended too.

If a jar didn't answer `spyc -r` at all, its task isn't in the list. Session info
(`Space s`) names it. A later `spyc -r` of the session takes it back, even while this spyc
runs.

## Environment variables

**`:setenv NAME=VALUE`** sets a variable for every program that this project starts from then
on: tabs, `!` and `$` commands, and your editor. Other projects don't get it. A program that
runs already keeps what it has, so restart a tab with `^a R` for it to see a change.

- The value is everything after the first `=`.
- **`:unsetenv NAME`** takes back a variable that `:setenv` set in this project.
- spyc uses the variables itself, for `$EDITOR`, `$PAGER`, `$SHELL` and `$SPYC_PANE_CMD`.
- It is gone when spyc exits. An `:upgrade`, and the first `^d` after you start spyc or run
  `spyc -r`, go on in a new spyc, which doesn't have it either. Programs that run already keep it.

**`:setenv -p NAME=VALUE`** saves it with the project too, so `spyc -r` sets it again before
the project's tabs start. **The session file holds the value as plain text**, so don't use
`-p` for tokens, keys or passwords. A later plain `:setenv` of the same name stops saving it.

### Keep a value out of files

A plain `:setenv` writes its value to no file. The prompt row, the [event
log](#the-sessions-event-log) and the history of `:` keep only `setenv NAME`. You can find
that line again with `Up`, but it sets nothing until you add `=VALUE`. **`:setenv`** alone
asks for `NAME=VALUE`, and keeps your answer in no history.

spyc refuses `:setenv NAME VALUE` and a misspelled `:setnv NAME=VALUE`. Its message and the
event log leave the value out. But the history of `:` keeps a misspelled line whole, so that
you can mend it.

A value you type in front of a command, such as `!FOO=token npm run dev`, is in the history of
your commands. The event log leaves it out where it [can](#the-sessions-event-log).

A tab in a jar never gets `COLUMNS`, `LINES`, `NOTIFY_SOCKET`, `LISTEN_FDS`, `LISTEN_PID`,
`LISTEN_FDNAMES`, `INVOCATION_ID` or `CLAUDECODE`, even if you set them. They describe another
terminal, the service that spyc runs in, or a Claude Code that started spyc.

## spyc's stderr

Programs write warnings and errors to a place called stderr. What spyc writes there, or a
helper program it starts, would spoil the screen, so it goes to a log. An example is macOS's
`MallocStackLogging: can't turn off malloc stack logging…` as a tab starts.

- **`⚠N`** in the status bar, just after the 🌶️ at its start, says that the log has N lines
  you haven't seen. Past 99 it is `⚠99+`.
- **`:stderr`**, or a click on the `⚠`, opens the log, with the newest line last. That
  clears the `⚠`, and new lines appear while it is open.

The log is also a file, `~/.local/state/spyc/stderr/<pid>.log`, or under
`$XDG_STATE_HOME/spyc` if you set that. The pager's title names it. When you quit, spyc
prints the path if the file has anything in it, and deletes the file if not. Old logs go
after a week. After an `:upgrade` the new spyc may write on in the same file, but `⚠N` and
`:stderr` count only its own lines.

A program that takes over the terminal, such as `$EDITOR`, `$PAGER` or the `$` shell, writes
its errors there as usual. So does spyc if it panics. What a harder crash prints is in the
log afterwards.

## The session's event log

If a message went by before you could read it, look here. **`:events`**, or `:log`, lists
what happened in the session with its time, the newest last. New events appear while it is
open, and `/` searches it.

From a shell, **`spyc events [NAME]`** prints the same without attaching. With no name it
takes the one session that runs, or lists every session with a log, newest first, and asks
which. `-n 20` prints the last 20 lines, and `-f` goes on printing what comes after.

### What it keeps

The log has the messages of the prompt row, but for hints, such as where the keyboard
went, and progress. It also has the events of the session's life:

- spyc starting, and `:q` or `spyc shutdown` ending it
- the first `^d` after a start, which moves spyc into a jar of its own
- each terminal that attaches, with its size, or detaches. If you didn't detach it, the log
  says why it left: its connection closed, or it went silent for too long, as when the
  computer sleeps.
- `:upgrade`, and each tab's jar moving to the new spyc's version, or why it stays on its
  old one until the next spyc asks it again
- a tab started, taken back from its jar after a restart, failing to start, or ending. If the
  tab ran a command, not a shell or an agent, and that had ended when `spyc -r` took it back
  after a crash, the log says that instead. An end is logged once: a tab that comes back
  already ended, as after `^d`, isn't logged again.
- the startup tabs that a launch opens, or those that a restored session doesn't open
- an agent connecting to spyc's tools or leaving them
- an agent that needs you, finishes or fails
- projects opened and closed, and settings loaded again

An `:upgrade` moves one tab's jar at a time. If a jar takes the new version and then says
nothing, the log names it, and spyc asks no other jar to move until it answers. If its
connection is lost instead, the others keep their old version until the next spyc asks them.
Either way the programs run on.

A command that sets variables, such as `FOO=token claude`, is kept as `FOO=… claude`, and so
is a background task's when it ends. A tab made of a task with `:task-to-pane` goes by the
name of its program alone.

- Where spyc can't tell where a value ends, as in `sh -c 'FOO=token claude'`, it leaves out
  the rest of the command too.
- If it can't tell a setting from the program after it, as in `FOO=token; claude`, the tab
  goes by the setting's name, `FOO=…`.
- A command that you type at `:` and spyc doesn't know, such as `FOO=token make` without its
  `!`, is named without the value too.

Don't count on this for a password: the value of a program's own option, such as
`--key=token`, is kept.

### What a line shows

Each line has the time, where it happened, and what happened, with an error in red. Where is
the project, and the tab if a tab did it, by its number in the pane (`web tab 2`). The
prompt row shows that too, so `web tab 2: claude finished` says which agent it was.

The dimmed ids at the end are for tracing a problem: the tab's `pane=` id (its
`SPYC_PANE_ID`), the `project=` id, and `conn=` for an agent's connection, which
`:activity dump` lists too. `/` finds them too.

An error stays on the prompt row until it has been drawn once. A notice that comes in the
same moment is only in `:events`.

### Where it is kept

The log is a file, `~/.local/state/spyc/events/<SESSION>.log`, or under
`$XDG_STATE_HOME/spyc` if you set that. So it survives a crash, `^d` and `:upgrade`, and the
next spyc on the session shows what came before. A file over 1 MB keeps its newer half.

`:name` takes the log along to the session's new name. Two sessions can have had the same old
name, and so the same log. Then:

- If the other one is running, only this session's own events go along. After a `^d` or a
  `spyc -r`, those are only the ones since then.
- If both had ended, the first to come back takes the old events of both.
