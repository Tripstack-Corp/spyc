# The agent pane

Part of spyc's [feature reference](../../FEATURES.md). The terminal below the file list, its tabs, and the ways text moves between it and spyc.

The pane is the terminal in the lower part of the screen, where your agents and shells
run, each in its own tab. You browse files above and talk to the agent below. To start,
press `^a c` and then `Enter`: that opens a tab with `claude`, unless you have chosen
another command.

This page uses a few words in spyc's own sense:

- An **agent** is a program that writes code with you, such as Claude Code, Codex,
  Antigravity (`agy`) or zot.
- A tab's **program** is what runs in it: an agent, a shell or any other command.
- The **divider** is the line between the file list and the pane. It holds the tabs'
  labels.
- A **jar** is a small process that holds one tab's program, so the program runs on if
  spyc ends. [Tabs in jars](#tabs-in-jars) has the details.

Other words are in the [glossary](../GLOSSARY.md). Every key is in the
[key reference](../KEYBINDINGS.md).

## Open the pane and move the keyboard

| Key | What it does |
|---|---|
| `^\` or `F10` | Hides the pane or shows it again. Its programs run on meanwhile. After `spyc attach` in a terminal such as Terminal.app, use `F10`: [`^\` detaches there](#attach-to-a-session-in-a-jar-of-its-own) |
| `^a c` | Opens a tab, and the pane if there is none yet |
| `F9` | Opens a tab with `claude --resume` |
| `^a j` | Moves the keyboard to the pane |
| `^a k` | Moves the keyboard to the file list |
| `^a +` and `^a -` | Make the pane taller or shorter |
| `^a z` | Zooms the part that has the keyboard, or ends the zoom |

`^a` means `Ctrl+A`, and so on. It is the prefix for the pane's keys: press it, let go,
then press the next key. `^w` works in its place. Wait after it, and a popup lists the keys
that can follow, in groups. A key that can do nothing just then isn't there.

### Zoom

`^a z` makes the part you are in fill the screen. `[ZOOM]` shows while it does.

- **In the pane,** the file list goes, and one line of spyc's stays at the top. It shows
  the status bar, or a message, a key you have begun or a prompt when there is one.
  `[ZOOM]` is on the divider.
- **In the file list,** the list fills the screen and the tabs' labels stay at the
  bottom. `[ZOOM]` is on the status bar. `^a 1` to `^a 9` then shows that tab full
  screen. A new tab brings the split back.

The keyboard stays where it was, and `^a j` and `^a k` do nothing while you are zoomed.
`^a z` again brings back the split you had. Hiding the pane ends the zoom too.

### Put the tabs in order

**`:tab-order N`** moves the tab you are in to place `N`, and the tabs between move up or
down one. `:tab-order` alone shows the order.

With the mouse, drag the tab's label along the divider ([Mouse](mouse.md)).

The actions `pane_tab_move_left` and `pane_tab_move_right` move it one place, and have no
key until you give them one with a [`map` line](../config/keymap.md#action-names).

A tab's number is its place, so `^a 1` goes to whichever tab is first now. The files an
agent claimed show its new number at once, and so do the agents on the agent board and
the question about held tabs. A post on the board keeps the number its tab had when it
was written. The programs run on meanwhile. The saved session keeps the order, and a tab
stays in its project.

### Send a key that spyc uses

spyc keeps `^a` and `^w` for itself, so a program in the pane doesn't get them as you
type them. These send them on, and `Esc` when spyc blocks it:

- **`^a ↓`** sends a plain `^a`. Claude uses that key itself, for example to expand
  notes.
- **`^w ^w`** or **`^w ↓`** sends a plain `^w`, which deletes a word in a shell or in an
  agent's prompt.
- **`^a Esc`** sends a plain `Esc`, on any terminal. Use it to interrupt a working
  Claude when spyc has blocked your `Esc`
  ([Claude's vim mode and `Esc`](agents.md#claudes-vim-mode-and-esc)). `Ctrl+J` isn't
  one of spyc's keys, so it goes straight to the program. In Claude it starts a new line
  in the message you are typing.

To type `^w` straight to the program, set `ctrl_w_prefix = false` under `[pane]` in
`~/.spycrc.toml`. Then `^a` is the only prefix while the pane has the keyboard. In the
file list `^w` stays a prefix, since no program there could take it.

Some programs ask for more exact keys, through the kitty keyboard protocol. spyc gives
them those keys: `Shift+Enter`, `Ctrl+I` apart from `Tab`, `Esc` apart from `Alt`,
`Ctrl+Alt` with a letter, and `Super`. Only the program that asked gets them. A shell it
leaves behind, or one you go back to with `^z`, gets ordinary keys. A program can also
ask to hear when a key repeats or is let go. That needs a terminal that speaks the
protocol, such as Ghostty, kitty, WezTerm, foot or iTerm2.

### What a program sees

The pane is a terminal of its own. A program that asks what the terminal can do gets the
pane's answers, not those of the terminal you run spyc in. A program that redraws in one
go is shown once the redraw is finished, so claude and brew don't flicker, even where
your own terminal can't prevent it. The pane doesn't show images that a program draws,
and a program in it can't write to your clipboard with OSC 52. How the pane answers:
[docs/architecture/panes.md → "Answering the child's queries"](../architecture/panes.md#answering-the-childs-queries).

## Send files to the pane

- **`^a s`** types the paths of your picks into the pane.
- **`^a P`** sends what is in your picks.
- **`^a i`** sends what is in the files of your inventory: those you picked there, or
  all of them.

Without picks, `^a s` and `^a P` use the file under the cursor.

### How paths are written

spyc looks up the directory the tab's program is in at the moment you press `^a s`.

- A path under that directory is relative to it, so an agent in its own worktree can
  open it as it stands.
- Any other path is absolute, and never shortened to `~`.
- When spyc can't read that directory, every path is absolute.
- A directory ends in `/`, such as `src/` or `./`. A symlink to a directory doesn't.
- A relative path that starts with `-` has `./` before it, so that no command takes it
  for an option.
- A name with characters that don't show, such as a line break, or one that isn't UTF-8 text
  isn't typed. spyc says which one it is, and types none of your picks. The same goes for
  `:prompt`.
- When the list is on another host, the path [says which](#send-the-path-of-a-file-on-a-host).

### When an agent asks you something

What spyc types could be taken for your answer. So while an agent asks you something, `^a s`,
`^a P`, `^a i` and your [prompts](../../CONFIGURATION.md#prompt-templates--prompts) send
nothing, and a message says why. Answer first, then press the key again.

- spyc knows of a question when the agent's hook tells of it or its screen shows it. Claude asks
  in the place of its input box, so nothing goes to Claude while that box isn't on the screen.
- An agent that asked you in plain words, with its input box ready, gets the path as ever. It may
  be your answer. So does one whose box is back after you answered a question, or after its turn
  failed.
- Claude's box is known with a long draft scrolled in it, and with the `/` menu or the list of
  subagents under it. In a pane that isn't in Claude's full-screen mode, a draft taller than the
  pane hides the top of the box, and then nothing is sent.
- At any other program, only a list of numbered choices with the cursor on one counts. A
  program that waits for one key, such as a `[y/N]` in a shell, isn't known to ask.
- What you type or paste yourself goes to the tab as ever.

### Large files and pastes

- When `^a P` would send more than 8 MiB, spyc shows the size and asks first. `y` or `Y`
  sends it, and any other key cancels.
- A yes is refused while other input still waits to reach the pane. Otherwise it goes as
  one paste, and the pane takes no other input until it is written.
- An ordinary paste of more than 8 MiB is refused.
- What you type while a program is busy waits for it, up to 8 MiB. So does a paste from a
  terminal that sends it as plain typing. Past that, typing stops at one place and spyc
  says so. Nothing you type after it is sent until you press `^c`, so the program never
  gets a text with a piece missing in the middle.
- A tab in a jar takes at most 16 MiB at once. spyc refuses a larger one and sends none
  of it.
- What `^a P` and `^a i` send always goes marked as a paste. spyc doesn't hold it for a
  shell, unless it already holds [lines you pasted](#paste-lines-into-a-shell). zsh puts
  it on the prompt. A shell that knows no paste marks, such as macOS's own bash, reads
  the marks as text and runs the lines.

### Paste lines into a shell

You can paste lines at a shell's prompt without running them. zsh, fish and a recent
bash ask the terminal to mark a paste, so they put the lines on the prompt for you to
edit. macOS's own bash (3.2), `sh` and `dash` never ask, and no shell has asked yet while
it reads its startup files. spyc holds the lines for such a shell and says so beside the
tabs:

```text
2 lines held till bash asks for paste marks · ^a > send · ^a Del drop
```

Where the tabs leave no room for that, the status line says it at each paste and key.

| Key | What it does |
|---|---|
| `^a >` | Sends the lines as they are, so the shell runs them. That program's later pastes then go straight in |
| `^a Del` | Drops the lines and what you typed after them. The key is Delete or Backspace, or a Mac laptop's delete key |

A click on either in the message does the same. Nothing else answers for you:

- What you type or paste meanwhile waits behind the lines, in order, and the count
  grows with it. `^c` waits too, so use `^a Del`.
- `^a x`, `^a R`, `^d`, `:q` and a change of tab work as always, and name what waits.
  `:pane-to-task` refuses, since a task holds nothing.

**What spyc holds** for such a shell is any paste with a line end in it, even one line,
since the shell would run it at once. A paste with no line end goes at once. spyc does the same in an
`ssh` tab and an agent's, in a [tab on a remote host](#tabs-on-a-remote-host), and behind
`sudo`, `env`, `docker exec` and the like. A program that isn't a shell, such as `cat`,
gets its paste at once. So does one that spyc doesn't know as a shell.

**A long line** (1,000 bytes on macOS, 4,000 on Linux) is held as well while the shell
reads its startup files, though it has no line end. The terminal would cut it there and
lose the Enter after it. It goes in once the shell is at its prompt. `dash` never reads
any other way, so there it waits for `^a >`. Any other program that reads whole lines, such
as `cat`, gets it at once, and spyc says that the terminal may have cut it. It says so too
when you type a line that long.

**When the lines go in by themselves:** once the shell asks for paste marks, and they go
in marked.

- If you had typed commands ahead, that is at the prompt after the last of them. If
  something else read what you typed, such as a question in a startup file, the lines wait for `^a >`.
- What you run from such a shell may ask for marks: vim, the editor of `git commit`, a
  zsh. That says nothing of the shell, so lines you paste once you are back wait again.
  They also do when that program left its marks on, as a lost `ssh`, an editor that was
  killed or a job in the background can.
- After `exec zsh` typed in a bash, the tab can say that lines are held till zsh asks
  though it has asked. `^a >` sends them.
- On macOS, lines you paste in the system's own bash or `sh` wait as well when you run it
  from a zsh, or put it in the zsh's place with `exec bash`. The tab goes on naming the
  zsh. The lines go on its prompt once you leave the bash, and `^a >` sends them to the
  bash now. spyc can't tell lines for a here-document, a `read` or `$(cat)` typed there
  from lines for the prompt, so those wait too, as do lines for a question that its startup
  files, or a script you `source` there, ask.

**Some pasted lines still run:**

- **In a zsh, fish or recent bash while a command runs.** They go to the terminal at
  once, as in any terminal. A program that reads them, such as `cat`, gets them. If none
  does, as with `sleep` or a build, the shell runs them at its next prompt.
- **In a bash 3.2 or `sh`** that is at the far end of an `ssh` or behind `sudo`, where
  another program asked for marks, or whose own command substitution, such as `$(fzf)`,
  asked for them and still runs.
- **In a tab on another host,** in such a shell that you run from a zsh or an editor
  there.
- **In another shell that never asks,** such as `dash`, `ksh` or `tcsh`, that you run from
  a bash, a zsh or an editor, or where a lost `ssh` left its marks on before you used `^d`
  and `spyc attach`.

## Suspend a program

**`^z`** in the pane suspends the tab's program, and `^z` again wakes it. This works for
an agent and for any other command, such as `htop`, `vim` or a long build. A line that joins
several commands stops [as a paused task does](shell.md#pause-a-task). The divider
shows 💤 meanwhile.

- In a **shell** tab (`zsh`, `bash` or `sh`), `^z` goes to the shell instead. So job
  control works as usual there. spyc stops other programs itself, because a full-screen
  program ignores a `^z` that is passed on to it.
- If spyc can't reach the program, the tab stays as it was, or goes back to that a moment
  later, and spyc says so.
- After you detach, `:upgrade` or `spyc -r`, the program is still suspended and the tab
  says so. `^z` wakes it.
- If you close the tab or quit, spyc wakes the program as it asks it to end. So it can
  save or clean up first, in the quarter of a second that any program has.

## Activity dots

Each agent's tab has a mark on the divider that says what the agent is doing:

| Mark | What it means |
|---|---|
| `●` that pulses, orange | It is working |
| `■` in red | It is **blocked**: it needs you |
| `■` in teal, or `◊` in mono | It is **done**: its turn is over and it is your turn |
| `✕` in red | A program reported that it **failed** |
| `○` in blue | It is **waiting** for work it started in the background, such as a build, that will wake it |
| `·` | It is idle |

A tab whose program has ended has another mark in this place:
[What a tab says when its program has ended](#what-a-tab-says-when-its-program-has-ended).

Mono is the display without colour, from `C` or
[`NO_COLOR`](../config/colour-depth.md#no-colour-no_color). Red and teal look the same
there, so done has a mark of its own.

How long a mark stays:

- **Blocked** stays until you press `Enter`, `Esc` or `^c` in the tab, or the agent
  reports something else. A question from Codex stays until it is answered. One that
  spyc read off the screen also goes when the question leaves the screen. A question
  from Claude that you answer by its number turns off the red once the tool starts, while
  the tab is in view with its [agent strip](../config/agent-hud.md) on.
- **Working** also shows in the turn of a prompt you queued in Claude, while its tab is in
  view with the agent strip on.
- **Failed** stays until you press one of those keys in the tab, or the program reports
  something else or ends.
- **Done** fades to idle after a while. If the agent finished while you were elsewhere,
  it stays teal at least until you look at the tab.
- **Waiting** sends you no notification. `:why-status` shows what the agent said it
  waits for.

When nothing is working nothing pulses, so an idle spyc draws nothing.

### What an agent did while you were away

When you come back to a tab that finished without you, the status bar sums up what
happened, until your next key:

```text
2 turns · 14 tools (Edit 6, Bash 5) · 6 files changed · done 12m ago
```

That is the turns it finished, the tools it called (for Claude), the files that changed
in its worktree and how long ago it finished. It never quotes the agent, and never says
what a tool acted on.

### Report a state from a script

A shell tab has no mark until you start an agent in it or a program in it reports a
state. Any program can, with the escape sequence `OSC 7501`. This one turns its tab red:

```sh
printf '\e]7501;state=blocked:kind=permission\e\\'
```

### Let spyc see an agent's state

The first time you start `claude`, `codex` or `agy`, spyc asks whether to show this
agent's live status and give it spyc's tools. It asks once for each agent, and the
answer holds for every project.

- **`y`** adds spyc's status hooks and tools to the agent's own configuration. Your
  settings and their order stay as they are. spyc writes nothing into your projects, and
  takes nothing back out when it ends.
- **`n`** adds nothing.
- **Any other key, or a paste,** puts the question off until the next launch, and goes on
  to the agent. The pane already has the keyboard when the question shows, so what you
  type to the agent must not answer it.
- **A key you typed before the question showed,** a `y` or an `n` too, goes to the agent and
  answers nothing.

A `y` or `n` you hold down answers this question only, not the next one. If your terminal
can't tell a held key from one pressed again, a few letters may land in the agent's prompt.

An agent finds new tools only when it starts, and Codex and Antigravity their hooks too.
So if one was already running when you connected it, spyc says to restart it, once for
each of its tabs, while that tab is in front. `^a R` there restarts it and goes back to
its conversation, if it has one. That ends the turn it is in, so spyc leaves the moment to
you. The next key takes the line away, and `:events` keeps it. Restart an agent that you
typed into a shell there yourself.

Codex also asks you to trust the project and to approve the hooks in `/hooks`. spyc
never approves them for you.

To see or change your answer:

- **`:hooks`** lists the answer for each agent.
- **`:hooks on <agent>`** adds spyc's part, and **`:hooks off <agent>`** takes it out.
- **`:hooks ask <agent>`** forgets the answer.
- **`:hooks on!`** also restarts the active Claude tab and goes back to its
  conversation. Use it when a running Claude doesn't pick the hooks up.

Without a name, these act on the agent of the active tab. A spyc older than 2.2 wrote
copies into your projects, which you can delete by hand
([INSTALL.md](../../INSTALL.md)).

### Where the state comes from

spyc uses the best source it has:

1. The agent's own reports, through spyc's hooks and its `report_status` tool. Claude
   and Codex report nearly everything. Antigravity reports part of it, and reports done
   only from `agy` 1.1.10 on.
2. The agent's screen, for a question it can't report, such as Antigravity's permission
   prompt or Codex's approval form.
3. When the tab last printed something.

[`docs/AGENT_ORCHESTRATION.md`](../AGENT_ORCHESTRATION.md) has the details for each
agent.

When a mark looks wrong:

- **`:why-status`** explains the active tab's mark, in the pager: the state, where it
  came from, how many seconds ago the tab last printed something and how its hooks are
  set up. The source is one of self-reported, program-reported, scrape-fallback (read
  off the screen), output-timing or process-exit (its program has ended). For a Codex tab
  it also says when spyc doesn't know which conversation the tab is in. spyc can't resume
  it then: when codex starts again, after a crash or by `^a R`, it starts a new one. If
  the tab's command is a script of your own that runs `codex resume --last`, spyc runs
  the script again as it is, and codex goes on in the last conversation.
- **`:activity dump`** shows the same for every tab, with the last report of each and
  its recent hook events. An event has its name, tool and ids, and never the arguments,
  prompts or replies. It is what the agent claimed, not proof that a hook ran.
- **`spyc --status-trace`** writes the same to a log.

## Notifications

spyc tells you when an agent needs you, as soon as its state changes. The settings are
under `[notify]` in `~/.spycrc.toml`, and [notifications](../config/notifications.md)
has them all.

| Channel | Blocked or failed | Done |
|---|---|---|
| Desktop notification | On (`desktop`) | On (`desktop_done`) |
| A pulse around the screen's border | On (`visual`) | Off (`visual_done`) |
| Terminal bell | Off (`bell`) | Off (`bell_done`) |

An agent is done once each turn, so by default only the desktop notification says so.

- **The desktop notification** names the tab, such as "codex needs you — tab 2 is
  blocked". With several projects open it names the project too: "codex in web needs you
  — web: tab 2 is blocked". It says what the agent waits for when spyc knows: "claude
  needs you: Bash" or "codex needs you: command".
- **The pulse** runs around the border in spyc's own colours and moves nothing on the
  screen. When it is for another project, a message says where: "web tab 2: codex needs
  you".
- **The bell** rings along with the notification.

**`desktop_via`** says how the desktop notification reaches you:

- `"auto"`, the default, uses this computer's notifier. Over SSH it asks your terminal
  instead, so the notification shows on the computer in front of you.
- `"system"` always uses the notifier of the machine spyc runs on.
- `"osc9"` always asks your terminal, which must know the OSC 9 escape sequence, as
  iTerm2, kitty and WezTerm do.
- `"both"` does both.

**`suppress_focused_tab = true`** silences every channel for the tab you are typing in:
the active tab of the project in view, while the pane has the keyboard. It is off by
default, and for a reason. The pane often has the keyboard while you work in another
application, and then you want to hear that the agent needs you. A tab that you can see
still notifies you while the file list has the keyboard.

**`:notify test`** fires every channel at once, even those you have turned off, so you
can see that they work without waiting for an agent.

## Scroll back through a tab

**`^a v`** opens the tab's history in the [pager](pager.md): up to 10,000 lines of what
the terminal showed or, for an agent, its transcript. The program runs on meanwhile, and
what it prints is there the next time you open the history. Once the terminal's history is
full, its first line says that any older lines are gone. A copy leaves that line out. In a
wide pane that is sooner: one of 200 columns keeps some 5,500 lines.

`Esc` goes back to the live tab. So does scrolling down past the end. You can type ahead:
keys that move or select wait for the first lines, and none of them goes to the program.

**`Shift-PgUp`** opens the same history a page above the end, and `Shift-PgDn` then pages
down it, leaving it past the end as `PgDn` does. A program that uses the key itself still
gets it: one on the full screen (claude's `/tui fullscreen`, vim, htop), or one that asked
for the kitty keyboard protocol or for xterm's modified keys. So does one in a tab that is
still starting or being taken back. The first time in a session that a pane with some output
has the keyboard and no other message shows, the bottom row names the key for about two
seconds.
`:hints off` turns that off, and it stops once you have used the key as often as a menu hint
takes to fade.

Many terminals keep `Shift-PgUp` for their own scrollback, so spyc never sees it there. In
such a terminal, use `^a v`, or free the key in the terminal's settings.

| Key | What it does |
|---|---|
| `/`, then `n` and `N` | Searches |
| `:N` | Goes to line N |
| `V` | Selects lines |
| `^v` | Selects a block |
| `y` | Yanks the selection |
| `l` | Shows or hides line numbers |
| `w` | Shows spaces and tabs |
| `T` | Switches between the terminal's history and the agent's transcript |
| `t` | Shows or hides tool calls, in a transcript |
| `c` | Shows or hides the times, in a transcript |
| `r` | Loads a transcript again |
| `H` | Shows help for this view |

Line numbers are off here at first. `[pager] scrollback_line_numbers = true` turns them
on. The pager's other keys work too.

`H` shows the help in the pane. `H` again shows the pager's full list of keys, and `Esc`
or `q` goes back to the history. Both the history and its help stay with their tab.

A full-screen program that isn't an agent, such as vim, htop or lazygit, keeps its own
history. `^a v` can't show it, so spyc says to use the program's own view.

### Read an agent's transcript

Claude Code, Codex and Antigravity save each conversation in a file. Codex's are the
`rollout-*.jsonl` files under `sessions/` in its own directory, `~/.codex` unless
`CODEX_HOME` says otherwise. Antigravity's are under `~/.gemini/antigravity-cli/`. From
such a file `^a v` can show the conversation itself: what you asked, what the agent
answered and the tools it called. The title then says `(transcript)` and not
`(history)`.

- **Replies** show as Markdown. On a mermaid diagram, `i` shows it in the terminal and
  `o` opens it in your image viewer.
- **Tool calls** show what they acted on, such as `⚙ Bash(Find foo call sites)` or
  `⚙ Edit(src/lib.rs)`. For Codex you see the start of the call as Codex wrote it. Below
  a call of Claude or Codex is one dim line of its result. Claude's has a count of the
  rest, such as `(+12 lines)`. `t` hides all this, and the choice holds until spyc ends.
- **A Codex transcript** has its messages, commands and tool calls, each once. It leaves
  out the instructions Codex adds and its reasoning.
- **`r`** loads the transcript again, since the agent goes on adding to it.
- With no transcript yet, as in a new conversation, spyc says so.

### Choose the transcript or the terminal's history

An agent that uses the full screen leaves no terminal history, so `^a v` always shows
its transcript. It does the same while a tab hasn't scrolled anything off the screen
yet.

When both exist, a setting under `[pane]` says which opens first:

- `claude_transcript_scrollback` is off, so Claude's terminal history opens first. A
  Claude tab's transcript is found through the `CLAUDE_CONFIG_DIR` that tab's Claude
  runs with.
- `agy_transcript_scrollback` is on, so Antigravity's transcript opens first.
- Codex has no setting. Its transcript always opens first.

`T` switches to the other one and back. `r` keeps your choice, and closing the view
drops it. So does `T` in another tab's history. Only the terminal's history has what
your shell printed before the agent started.

### When each message was written

Agents show no times, but their transcripts have them. spyc shows your local time, such
as `14:02`, dim and to the left of the text.

- The time is beside the first line of a prompt, a reply or a tool call, wherever the
  minute changes. If the text opens with a code block, a table or a diagram, the time is
  beside its first line of text, below the border.
- A message in the same minute as the last time shown has none. Nor has one whose record
  has no time, or a tool's result.
- A line such as `── Sat 2026-12-19 ──` shows where a new day begins.
- The times and date lines are only there to read. Searching and wrapping work as they
  would without the times. What you copy with `V`, `^v`, `y` or `Y`, or save with `s`,
  has neither.
- `c` hides the times or shows them again. The choice holds for each history you open
  after it, and for one you load again with `r` or `t`. The text never wraps anew when
  the times come and go.
- With line numbers on, the times are on the far left and the numbers beside the text.

### Long transcripts

A transcript loads in the background with its newest lines first, so spyc doesn't stall
and what you read doesn't move. The newest messages show at once, however long the
conversation is, and the view goes back to the first one. For a Codex conversation that
you forked, that is the first message of the one it came from.

While older lines are still loading:

- The bottom row says so when you are at the top.
- A search that finds nothing says "so far", and goes to its hit once that has loaded,
  unless you move meanwhile.
- `N`, or `n` after `?`, stays on the oldest match there is and says so. Press it again
  once more has loaded.
- Lines have no numbers.
- `:N`, `y`, `Y`, `s` and `v` need the whole view, so they ask you to wait.
- `g` goes to the oldest line there is, then on to the first message once that has
  loaded, unless you move meanwhile.

Some things are left out, and the view says so:

- the oldest lines past 100,000
- a message of more than 16 MiB, with a line in its place that gives its size
- the rest of a file that is cut short or written over while it loads

### Read Antigravity's reasoning

**`^a t`** opens the thinking history of the active `agy` tab. Each prompt shows as
`❯ …`, followed by the reasoning recorded for it, oldest first. Replies and tool calls
are left out. Times and date lines work as in a transcript. A long conversation shows
its newest turns, under a line that says older ones were left out. `r` loads it again,
and `Esc` or scrolling down past the end goes back to the live tab.

## Open a path that the pane shows

- **`gf`** goes to the file that the pane's output last named.
- **`gF`** also opens it in the pager at the line the output gave. That line is counted in
  the rows the pager shows, so in rendered Markdown or laid-out JSON it isn't the file's
  own line. `m` shows the file as it is written.

In a tab on another host, both show [the host's file](#files-on-a-host) in the pager.

spyc looks through the last 200 lines of output, those that scrolled away included.
While `^a v` is open, it looks only at the part of the live tab that fits the pane. The
newest path that exists wins. A path that was wrapped onto the next row, by the terminal
or by the agent, is put back together. A `?` or `!` right after a path, as in "shall I open
notes.md?", is taken for the sentence's, unless there is a file whose own name ends that way.

spyc skips the text you are typing to Claude, Codex or Antigravity and the status line
under it. For Codex and Antigravity it also skips a question about approval that is on
the screen.

A path that starts with `~/` is looked for in your home folder. A relative path is looked
for in these places, in this order:

1. the tab's directory
2. the root of its worktree, since `cargo` run in `src/` prints paths from the root
3. the directory of the column you were in last
4. the root of that column's worktree
5. the project home

`J` uses the same order for the path it offers. So does an uppercase letter in
[Quick Select](#quick-select--labelled-overlay-picker).

## Tabs

| Key | What it does |
|---|---|
| `^a c` | Opens a tab: asks for the command |
| `^a C` | Opens a tab: asks for the command, then the directory |
| `^a 1` to `^a 9` | Goes to that tab |
| `^a n` or `^a ]` | Goes to the next tab |
| `^a p` or `^a [` | Goes to the previous tab |
| `^a ^a` | Goes back to the tab you were in last |
| `^a r` | Renames the tab |
| `^a R` | Restarts the tab, for example after you update its agent |
| `^a F` | Forks the tab |
| `^a K` or `^a x` | Closes the tab |
| `^a .` | Opens the tab's menu |

A `+` on a tab without an [activity dot](#activity-dots), such as a shell's, means that
it has printed something since you last looked at it.

When the labels don't fit on the divider, spyc shortens them so that every tab can still
be seen and clicked. With so many tabs that not even their numbers fit, the last ones
aren't shown. Labels that begin alike keep the part that tells them apart. Next to
`watercooler-dashboard`, `watercooler-cloud` becomes `…cloud`, or `water…cloud` where
there is room.

### Open a tab

`^a c` offers your default command. That is the first of these you have set:

1. the environment variable `$SPYC_PANE_CMD`
2. `[pane] default_command` in `.spycrc.toml`, such as `default_command = "codex"`
3. `claude`

In the command:

- `%` stands for the files you have picked, or the one under the cursor when you have
  none, as it does after `!`. Each path is written from the tab's directory, so
  `tail -f %` follows the file under the cursor. For a plain `%`, type `%%`.
- You can set variables first, as in a shell.
  `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1 claude` is still a Claude tab.
- A line of several commands, such as `cd api && npm run dev`, runs as it does in a shell,
  but its tab is named after the first word, so to start an agent in another directory
  use `^a C`: spyc doesn't see the one in `cd api && claude`.
  When you close the tab, the command that runs is asked to end, as any program is, and
  the ones after it never start. What the line starts with `&` runs on.

`[pane] new_tab_cwd` says which directory a new tab opens in, from `^a c` or `F9`:

- `"project_home"`, the default, is the project home, wherever you are browsing. A
  project without a home uses its start directory.
- `"worktree_root"` is the root of the worktree or repository that the column you were
  in last is in. `gw` goes to the same place.
- `"browse_dir"` is that column's own directory.

Inside an archive no program can start, so the last two use the directory that holds the
archive. `^a C` asks for the directory each time, as `:cd` does, and offers the worktree root.

While the file list shows [a folder on a host](#folders-on-a-host), a new tab opens on that
host, in that folder, whatever `new_tab_cwd` says ([more](#a-new-tab-from-a-folder-on-a-host)).

**A tab's command line isn't private.** spyc saves the command with its arguments, so it
can start the tab again later, as when you restore a session whose program has ended.
While the program runs, other users of the machine can see its arguments too, in `ps`
and tools like it. Put a token or a password in the environment, or in a file the
program reads.

### Open tabs when spyc starts

List them under `[pane]`, and spyc opens them at launch as if you had pressed `^a c` for
each:

```toml
[pane]
tabs = ["claude", "zsh"]
```

A `[[pane.tab]]` table does the same for one tab, and can also set its `cwd`, `label`
and `agent`. `agent` is for a command that starts an agent under another name, such as
`npx @openai/codex`. The command runs as you wrote it, and spyc treats the tab as that
agent's.

- Your own list opens without asking. That is one in `~/.spycrc.toml` or in a project's
  file under `~/.config/spyc/projects/`.
- A list in a project's own `.spycrc.toml` opens only after you approve it. In the
  pop-up `y` runs it, `n` never does and `Esc` means not now. Any other key or a click
  only makes the screen's border pulse. The approval is for those exact commands and
  directories, so spyc asks again when the list changes. Once you approve it, it opens
  in place of your own list. After `n` or `Esc`, your own list opens.
- `:startup-tabs` shows your answer, and `:startup-tabs forget` clears it.
- When a tab's `cwd` isn't a directory, the tab opens in the default one and the message
  at launch names it. A long path is cut at its front, so you see its last folders.
- `spyc -r` brings back the saved tabs and doesn't open these.

More: [Startup tabs](../../CONFIGURATION.md#startup-tabs--pane-tabs).

### See what a tab runs

**`:pane-info`**, or **info** in the tab's menu (`^a .`), shows in the pager:

- spyc's own version and build
- the tab's label and id, its project and its agent
- the command spyc started, its process id (pid), how long ago it started and its version
- its jar's socket, pid, version and build, if it is in one
- the process now in front in the terminal, with its pid, command line, directory and version

So a shell tab where you run `vim` shows the shell as started and `vim` in front. What
spyc knows shows at once, and the rest follows. If a jar doesn't answer, the rest says
`unknown` and why.

**Each version is that of the program that runs, not of the one installed now.** If Claude's
is older than the one you installed, `^a R` in its tab starts the new one. A jar that is of
another build than spyc says `not spyc's build`.

spyc starts no program to ask its version, so an agent's can be `unknown`:

- Claude keeps a record of its version, so it is nearly always known.
- Codex gives one only in a conversation that began as it started. After you resume a
  conversation or begin another, it is unknown. So is that of a Codex you start in a shell
  without `--no-daemon`.
- agy gives one in its status line, which spyc reads with its [hooks](agents.md) in place.
- zot gives none. Nor can spyc tell the version of an agent on another host.

When an agent gives none, spyc takes the one that the path of its file names, as Homebrew's
`Caskroom/codex/0.180.0/bin/codex` does. Any other program has a version here only if its path
names one so, as `/opt/node/v22.1.0/bin/node` does. A version that a slow disk keeps back for
more than two seconds is `not known yet`: ask again.

An agent gets the same from the `get_pane_info` tool ([agents](agents.md)).

### Restart a tab

**`^a R`** starts the tab's command again in the same directory. The tab keeps its
number and the name you gave it. While the program still runs, spyc asks first. It also asks
before it starts a tab that a restore left unstarted, if that may send an agent [its prompt
again](projects.md#tabs-that-were-given-a-prompt).

What the terminal showed before is gone, but an agent goes back to its conversation, the
one that `spyc -r` would resume. **So after you update Claude or another agent, press
`^a R` in its tab.** A few cases differ:

- A tab with no conversation yet starts afresh and says so.
- So does a Codex or zot tab whose conversation spyc never learned, because the last one
  in the directory may be another tab's. Type `/resume` in Codex or `/sessions` in zot
  to go back to one.
- spyc never takes a conversation that an earlier tab is in.
- A shell in which you started an agent comes back as the shell.
- The tab's scope claims hold while it resumes.

When you restart a tab whose program had ended, spyc names anything that program left
running, such as a server in the background, by pid and command. It names up to three
and counts the rest, and it leaves them all running. It can only name what it can tie to
that program, so it doesn't name:

- a program whose environment spyc can't read. macOS hides that of its own programs,
  such as `sh` and `sleep`. Linux hides that of another user's program and of one that
  guards its memory.
- a program that changed the variable that names the tab's jar, or that went into a
  session of its own, as a daemon does.
- anything at all, if the last program ended before spyc could tell which process it
  was.

### Fork a tab

**`^a F`** opens a new tab that carries on the same conversation as a branch. The first
tab stays as it was.

- **Claude and Codex** can branch. spyc runs `claude --resume <id> --fork-session` or
  `codex fork <id>`. The agent shows the old conversation again, and `^a v` has it too.
  A tab that hasn't had a prompt yet has nothing to fork.
- **Antigravity and zot** can't branch a conversation, so spyc says so.
- **A line that runs more than Claude**, such as `claude && make`, is refused.
- **A Codex command** that spyc can't rewrite exactly is refused, rather than forked
  with other settings.
- **Any other program** gets a second tab with the same command, in the directory the
  first one is in now. A line such as `cd api && npm run dev` starts where the first tab did.

[`docs/HARNESS.md`](../HARNESS.md) §4 has the details for each agent.

### Close a tab

**`^a x`** closes the tab and ends its program. If the program still runs, spyc asks
first. `y` closes it, and any other key keeps it. A tab whose program has ended closes
at once. A shell saves its history first and ends its background jobs
([When a shell's tab ends](shell.md#when-a-shells-tab-ends)).

A tab that says `may still run`, with an amber `?` as its mark, needs more care. Its
program closed its terminal but may still run:

- `^a x`, `Space x`, `:q` and `:pane-to-task` ask first, and name the program. A key you
  typed before the question showed doesn't answer it.
- `:detach project` and `:upgrade` would end the program, so they refuse until you close
  the tab. So does `^d`, in a spyc that isn't in a jar of its own yet.
- On macOS such a tab can count as running instead, and spyc asks as it does for one.
  That is so when the program, or the shell that started it, opened `/dev/tty`, as bash
  does when it starts.

Closing the tab ends that program too. It gets a hangup and a kill two seconds later if it
still runs. If you quit or detach in those two seconds, spyc waits. Only when spyc itself
is killed then can a program that ignores the hangup run on.

### Codex's own directory

A Codex tab keeps the `CODEX_HOME` it started with. spyc uses it to restart, save,
restore and fork the tab and to find its transcript. The default is `$HOME/.codex`,
after your shell's startup files and any `:setenv`. How spyc tells two Codex launches
apart is in [`docs/HARNESS.md`](../HARNESS.md).

## Tabs in jars

Each tab's program runs in a `spyc-jar`, a small process that holds the program's
terminal. So the program runs on when spyc ends, and spyc can take it back. A program
that spyc takes back never stopped, and nothing is started a second time beside it.

### After a crash or a closed window

If spyc crashes, or you close its window or lose the SSH connection, your programs run
on. Which command brings them back depends on whether you had detached spyc with `^d`
before:

- **You had.** A closed window doesn't end spyc itself. Run
  [`spyc attach`](projects.md#attach). If it says that no session is running, run
  `spyc -r`.
- **You hadn't.** Run **`spyc -r`** to have spyc back in this terminal. `spyc attach`
  works too, and also moves spyc into a
  [jar of its own](#attach-to-a-session-in-a-jar-of-its-own).

Each tab gets its program back, still running, with what it printed meanwhile. A closed
window or a dropped connection ends spyc quietly, with no crash report. A `!` command
that was running comes back as a background task. If no saved session has it, spyc
offers it with the [jars that no spyc owns](#jars-that-no-spyc-owns).

- **A command that ended while no spyc had its tab isn't run again,** since it may be a
  deploy. `spyc -r` brings the tab back ended, and so does `spyc attach`. `^a R` runs it
  again, and [`:start-held`](projects.md#start-the-tabs-that-a-restore-left) runs all
  such tabs of the project. That is so for a dev server too, and for whatever ended the
  command: itself, a signal, a crash or a restart of the machine.
- If the command ended less than a minute before you were back, its jar still has the
  end. The tab then shows its last screen, a line that says so and how it ended, such as
  `exited 0`. After that minute the tab reads `exit unknown`, and says when the
  machine has restarted since.
- **`spyc -r` runs a command again only when you had quit,** or closed its project, while
  it ran. A session that 3.0 saved as you quit doesn't say so. The first `spyc -r` after
  you update brings its commands back ended, once, and
  [`:start-held`](projects.md#start-the-tabs-that-a-restore-left) starts them, in each
  project.
- **A shell or an agent that was running starts again,** and the agent goes back to its
  conversation. That is so when it was killed or terminated too. If it ended by itself less than a minute
  before you were back, the tab shows how, such as `exited 0`, and `^a R` starts it. One
  that caught the signal and then exited, often with `exited 143`, counts as ended by
  itself. After `spyc attach`, only `^a R` starts one that has ended.
- **An agent that a line only leads to, such as `sh -c 'cd api && claude'`, counts as an
  agent.** A script of your own that starts one is a command, unless you name its `agent`
  in [`[[pane.tab]]`](../../CONFIGURATION.md#startup-tabs--pane-tabs).
- What you type or paste while spyc takes a tab back reaches the program once the tab is
  back. `^d` and `:upgrade` ask first, since it would be lost. If the program you pasted
  lines at has ended by then, [the lines wait](#paste-lines-into-a-shell) for its shell.
- **A tab that had ended before you quit, or before a crash, stays ended,** whether it
  ran a command, a shell or an agent. The tab reads `exit unknown`. `^a R` starts it
  again, an agent in its conversation, and `:start-held` starts all such tabs of the
  project. If you have gone on with that conversation in another spyc, the agent starts
  fresh and the message says so. One whose command
  [gives its agent a prompt](projects.md#tabs-that-were-given-a-prompt) may read `not started` instead. A shell or an agent that a restart of the machine
  ended can stay ended too, when spyc saw it end first. Sessions that 2.4.1 saved don't
  say which tabs had ended, so there a shell or an agent starts again.
- **A command that never got to run is started by `spyc -r`,** as when spyc went down
  before the tab had started. So may be one that ended the moment it started.
- If spyc can't tell whether the program read the last thing you sent, it doesn't send
  it twice. It says how much may be missing.
- For a few seconds at most, your keys may wait until the jar says which program asked
  for [more exact keys](#send-a-key-that-spyc-uses).
- An agent keeps spyc's tools. A call it makes while no spyc has its tab waits for one.
  If none comes, the call fails and the agent's connection stays.
- spyc waits for a jar that is busy or stopped for as long as it runs, and the tab says
  so. A jar lets spyc go when it hasn't heard from it for 10 seconds, as when spyc is
  suspended. A `!` command or a background task is then taken back in the same way, and
  its output goes on from where it stopped.

You can quit while tabs are still coming back or starting. The quit ends their programs,
and the next `spyc -r` starts each tab again. If you restore a session just after you
quit it, or open a project just after you closed it, its jars may still be ending. Each
tab then starts again, once, as soon as its jar has gone, and an agent goes back to its
conversation. `^a R` changes nothing meanwhile. This holds even if spyc crashes in
between.

`:pane-to-task` and `:task-to-pane` can't move a tab or a task that is still starting.
spyc says so, and the move works once the program runs. A tab that you make a background
task keeps its jar.

What you type or paste into a tab that is still starting, such as right after the `y` of
`^a R`, is held and goes to its program once that is ready. The tab reads `[input held]`
meanwhile.

- `^c` drops what you had typed there and goes on to the program. A shell still in its
  startup files stops them there, so what comes after in them isn't set.
- Lines that you paste follow [the rule for a shell](#paste-lines-into-a-shell): one that
  never asks for paste marks gets them only by `^a >`.
- A program that is slow to set up its terminal would lose the end of a long line (over
  1,000 bytes on macOS, 4,000 on Linux). So a line that long waits up to 10 seconds for it.
  If the line goes in after all, spyc says that the terminal may have cut it.
- If the program doesn't start, or you close or restart the tab first, none of it is sent
  and spyc says how much it was.
- A tab holds up to 1 MiB, and says so when that is reached. If you were typing, `^c`
  starts again from nothing. If the tab holds lines for a shell, `^a Del` does.

When one spyc hands its tabs to another, by `^d`, `:upgrade`, `:detach` or `:attach`,
only `^a R` starts a tab whose program has ended.

### What a tab says when its program has ended

An ended tab keeps its name. Its mark, between its number and its name, shows that the
program ended. While the tab is in front, the divider also says how, where the tab's
folder was:

```
─[4]  shell@studio ─[5]✕ shell@studio ── exited 0 · ^a R starts it again ───
```

| Mark | What it means |
|---|---|
| `✕` in grey | The program ended well |
| `✕` in red | It ended with an error, or a signal ended it |
| `?` in amber | spyc doesn't know how it ended, or it may still run |

The mark takes the place of any other, such as an agent's dot or `💤`. In mono
the words tell a good end from a failed one. In a narrow
window, `^a R starts it again` goes first, then the numbers of your background tasks, then
how the program ended, before any tab's name gets shorter. The mark always stays. The
tab's menu, `:tab-order`, `:agent list`, the notifications and `:events` have the words too.

| On the divider | What it means | What you can do |
|---|---|---|
| `exited N` | The program ended with that exit code | `^a R` starts it again, without a question. So does `:hooks on!` for a Claude tab |
| `ended by signal N` | A signal ended the program, such as 9 for `kill -9` | The same |
| `exit unknown` | The program ended and spyc couldn't learn how. The tab shows what the jar's record says. A tab that had ended before a quit, a crash, `^d` or `:upgrade` says this too | `^a R` starts it again |
| `may still run` | The program closed its terminal and may still run | See [Close a tab](#close-a-tab) |
| `not started` | The tab couldn't start. It says why | See [When a tab can't start](#when-a-tab-cant-start) |
| `detached` | The program may run on, but this spyc doesn't have it. The tab says why. This isn't the detaching that `^d` does | See [When spyc doesn't have the program](#when-spyc-doesnt-have-the-program) |
| `jar unreachable` | spyc can't find the jar, and can't tell whether the program ended | See [When spyc doesn't have the program](#when-spyc-doesnt-have-the-program) |
| `jar lost` | The jar has gone, and its program may have outlived it | See [When a jar is lost](#when-a-jar-is-lost) |

A tab marked `[not answering]` hasn't ended. Its jar has said nothing for a few seconds,
because it is stopped or the machine is very busy. Wait: nothing is ended, and the tab goes
on by itself.

### List your jars

**`spyc --jars`** lists every jar: its tab's label, whether it is a pane, a task or a
`!` command, its agent and project, the pids of its program and of the jar, the build
the jar runs and the spyc that owns it, if any. A jar without a label goes by its
command, or else by the directory its program started in.

A jar keeps a record beside its socket, `<socket>.log`, when it fails or its program
ends before spyc has collected the exit. It has the reason or the exit code or signal.

- `spyc --jars` names the record, and so does a tab whose jar failed. A tab whose jar
  went after its program ended says how the program ended. `:stderr` has the jar's exit.
- The record of a jar that has gone stays until a tab or `spyc --jars` has shown you all
  of it. A line in `:stderr` doesn't count, nor does what you saw before the record
  grew.
- When a tab starts a new jar, the old record becomes `<socket>.<n>.log`. The tab says
  where it is, and whether the last jar failed or how its program ended.
- A record can also hold notes, such as an upgrade that the jar refused. A tab may show
  one, but never as the reason that its jar failed or ended.

The rest of this section is for when something goes wrong.

### Restart a tab whose program runs

`^a R` asks first, ends the program in its jar and waits for the jar to go. Then it
starts the tab again, with a jar or without. The tab says what it is waiting for, for as
long as that takes. No message says that a tab has started before its program has.

- `^a x` during the wait closes the tab and starts nothing. spyc says that the program
  was told to end in its jar, which it names, and that it didn't see the end.
- Another `^a R` once the program has ended leaves the tab to that start. If the start
  hangs, `^a x` closes the tab.
- If the program ended and spyc then couldn't start it again, the tab says why. The next
  `^a R` or `spyc -r` starts it, and an agent goes back to its conversation.
- If the jar's socket is missing, as when something cleans `$TMPDIR`, spyc waits for the
  jar to put it back, which takes up to a minute, and says so. After a little over a
  minute it gives up and starts nothing. When the jar's lock file has gone too, the jar
  may be ending, and spyc gives up after 20 seconds. The tab, and a second `^a R`
  meanwhile, say that `^a R` starts it again once its jar can be reached. While the tab
  still has its own connection to the jar, spyc ends the program over that.

`^a R` refuses and says why, and sends the program nothing, when:

- another spyc has the jar. spyc asks at that moment, and names its pid.
- the tab's program has ended or never started here, and another spyc runs the same tab,
  as when two saved sessions name it. The tab says so and names the program's pid. End
  it there, then `^a R` starts the tab here.
- a file of spyc's names the tab and can't be read. The message names the file. Move it
  away, then `^a R` starts the tab.
- this spyc has no token for the jar
- the jar doesn't answer
- nothing can tell whether the jar runs
- spyc can't write in the folders where it notes a tab's start, or the disk is full. Or
  the folder for the jars' sockets is missing and spyc can't make it, or its path is too
  long for a socket. A message names the folder, and the tab stays as it was, on this
  machine or on another host. Once that is mended, `^a R` works.

If the jar's connection closes before spyc sees the program end, nothing starts, and the
tab says so. What you can do depends on the jar:

- **It still runs.** `^a R` asks again, ends the program in the jar if it hasn't ended,
  and starts the tab.
- **It has gone.** The tab can't be restarted, since another spyc may have started the
  program again by then. `^a R` and `:hooks on!` give the `kill` that ends what still
  runs, and `^a x` closes the tab. The same goes for a restart that was refused because
  the jar didn't answer, when that jar then dies.

### When a tab can't start

The tab says why, and the divider mostly says `not started`. When an earlier program of the
tab may still run, or nothing names it, that can be `detached`, `jar lost` or
`jar unreachable` instead. What `^a R` does then depends on the program the tab had
before:

- **It had none, or spyc saw it end.** `^a R` starts the tab.
- **It may still run,** as when a spyc before 3.1 ran the tab without a jar. `^a R` looks for it
  first. While it runs, spyc starts nothing and gives the `kill` that ends it. Once it
  has ended, `^a R` starts the tab. That also holds in a later session. If it runs as
  another user, as with `sudo`, that `kill` starts with `sudo` too.
- **Nothing says which program it was.** `^a R` never starts the tab, and the tab says
  that it can't be restarted. Press `^a x` to close it, then `^a c` and give the same
  command.

That last case is rare. It happens when:

- The session was saved while the tab was starting, so it names no program.
- The tab was in another jar than the session says. That jar still ran as `spyc -r`
  began, and had gone before spyc could take it back.
- The jar was asked for the program and was killed before it answered.
- spyc ended, or lost the tab as `detached`, before the jar first answered. `^a R` and
  `:hooks on!` then name the jar that the tab asked for.

There is one exception. If spyc noted that nothing had begun yet, as with a slow
`spyc-jar`, the tab can start: `spyc -r` starts it, or `^a R` after an `:upgrade`.

Some tabs can start as soon as the cause is gone, with `^a R`:

- one whose directory isn't there
- one whose jar ended before spyc asked it for the program, or for want of a thread
- one whose new jar couldn't start after `^a R` had ended the old program
- one whose start spyc couldn't note in its state folder, as on a full disk

If the path of the directory for the jars is too long for a socket, the tab names the
directory and the variable that sets it. It starts nothing.

**A slow start isn't a failure.** A program can be slow on a busy machine, or while
macOS checks a new one. spyc waits for as long as the jar runs. After 10 seconds the tab
says that it hasn't started yet, and it opens once it has.

**A start that failed late** may have left its program running. That program was told to
end. `^a R` starts the tab once it has ended. While it runs, `^a R` ends it in its jar
or, if the jar has gone, starts nothing and gives the `kill`.

### When spyc doesn't have the program

The program of a `detached` tab may still run. The tab's screen says why spyc doesn't
have it, so read that before you press `^a R`. `^a x` closes the tab and leaves the
program running.

| Why | What you can do |
|---|---|
| Another spyc has the jar. The tab names its pid | Use the tab in that spyc. `^a R` starts nothing here while that spyc has it |
| This spyc has no token for the jar. The token is a small file that lets spyc talk to it | `spyc --jars` lists the jar and its pid. `^a R` starts nothing |
| Nothing can tell whether the jar still runs | `^a R` starts nothing while that is so |
| The jar runs but can't be reached. Its socket went with the runtime directory, as when you log out and in again within a minute | Wait up to a minute for the jar to put the socket back. Then `^a R` takes the tab back with its program untouched. If the jar ends first, the tab becomes `jar lost` |
| The jar sent a message that this spyc doesn't know, as the jar of a newer spyc can | See [below](#a-jar-from-a-newer-spyc) |
| The program outlived its jar | See [When a jar is lost](#when-a-jar-is-lost) |

**The jar can't be found at all.** Sometimes nothing shows whether a tab's jar ended:
the session didn't record which process it was, and a logout removed its socket and lock
file. `spyc -r` then goes by what the session says of the program:

- If the program or anything it started still runs, the tab is `detached` and nothing
  starts.
- If all of it has ended, a shell or an agent starts again. A command comes back ended,
  unless you had quit spyc.
- If the session didn't record the program, or was saved while the tab was starting, the
  tab is `jar unreachable` and nothing starts.

An open tab that finds no such jar as it takes its program back is `jar unreachable`
too. `^a R` on an unreachable tab starts nothing while the jar can't be found, and says
so. The detached one reads `not started` once its program and all it started have ended,
and `^a R` starts it then.

### A jar from a newer spyc

The tab shows this:

```text
[spyc: this tab's jar sent a message this spyc doesn't know (kind N), so the tab let go of it. Its program runs on in the jar. A newer spyc can take it back: :upgrade. ^a R ends the program and starts it again; ^a x closes the tab and leaves the program running.]
```

spyc doesn't try that jar again by itself. `:upgrade` to a newer spyc takes the tab
back, still running. `^a R` asks first, then ends the program and starts it again. If
the jar sends such a message again meanwhile, `^a R` stops, says so and starts nothing.
A tab that `spyc -r` takes back from such a jar is left the same way.

### When a jar is lost

A jar can be killed while its program runs on, if that program ignores the hangup. The
tab then reads `jar lost`. After a `spyc -r` it reads `detached`, with a note that
the program was still running when the session was restored.

`^a R` starts nothing while the program runs. It gives the `kill` that ends what is
left, with every pid, then the commands of up to three of them and "and N more". You can
end them or keep them. Closing the tab keeps them. Once they have ended, `^a R` starts
the tab, in a later session too. A tab that `spyc -r` left `detached` then reads
`not started` and says that you can start it. It doesn't start by itself.

- Once the program itself has ended, spyc can't be sure that what still runs in its
  process group belongs to it, since a later program may have the same pid. So `^a R`
  starts nothing beside that, and names no pid. The note that `spyc -r` writes names
  none either, for the same reason. If only such a process still runs, the note says
  that spyc can't tell whether it belongs to the program.
- If the jar was lost during a restart, or before you answered its question, `^a R` does
  the same. No message says that the program of such a tab still runs, since spyc didn't
  see its end.
- If the jar had already let spyc go, and has gone when spyc comes to take the tab back,
  the tab reads `jar lost` too, and nothing names its program any more. `^a x` closes
  it, and `^a c` opens a new one. The same goes for a tab from a save that names no
  program.

### Jars that no spyc owns

A crash that no `spyc -r` followed leaves jars behind. The next spyc you start names
them in a pop-up, each with the session that saved it, if any:

- **`r`** takes them back as tabs and tasks, still running.
- **`d`** asks whether to end them. Only **`Y`** does.
- **`Esc`** leaves them running.

You can't end a program by a word typed by accident: that takes a lowercase `d` and then
a capital `Y`. Keys you typed before the pop-up was drawn don't answer it. Nor does a
letter with `Ctrl` or `Alt`, so `^d` does nothing here.

**A program that has ended** is shown as ended. The jar of a tab's program goes a minute
after that end, and is then offered no more. Until then `r` brings it back as a tab with
what it last showed and how it exited, and `^a R` starts it again. A `!` command or a
task comes back as a background task, with its output and how it exited. `d` asks to end
only the programs that still run, and names the ended ones apart. When none still runs,
it asks whether to discard their jars.

**spyc asks each jar again before it does anything,** for `r` and `d` alike, and leaves
out a jar that another spyc has taken since. Until each has answered, the pop-up says that
it is asking, and only `Esc` does anything. If none is left, the pop-up closes and says
so. `r` also leaves a jar that another spyc has saved since, or whose session a `spyc -r`
is restoring now, and names the spyc that has it. `Y` asks all of this once more before
it ends any.

If a jar has gone since the pop-up came up, `r` opens a tab that says so and doesn't start
its program again. Only a tab that this spyc had kept saved, unopened, is restored as any
saved tab is.

If you end the jars of a session while the list of another `spyc -r` is open and then
choose that session there, it says that each program ended, not by this spyc. A shell or
an agent starts again, and a command's tab comes back ended. A shell or an agent that is
restored just as another spyc ends its jar says that its program has ended, waits for the
jar to go and starts again.

**Some jars aren't offered,** because another spyc or a restore is using them.
`spyc --jars` lists every jar. These are left out:

- jars that another spyc is taking over, after `^d` or `:detach`
- jars of a session that `spyc -r` is restoring, asks whether to take over or has only a
  copy of
- jars of a session
  [saved on another machine](projects.md#a-session-saved-on-another-machine) that you
  took over with `t`: while spyc checks them, after you drop that with `Esc`, and in a
  spyc that was refused the session
- a jar that a `spyc -r` kept for a later restore because it didn't answer. It stays
  that restore's, also for a spyc started meanwhile. The tab stays in the session
  unopened, and `Space s` names it and says why. `^d` and `:upgrade` hand it on, and the
  spyc that takes the session takes the jar back.
- a jar that spyc is still starting or hasn't saved yet
- a jar that another running spyc has saved in its session. spyc asks that one first. If
  it doesn't hold the jar, the jar is offered. If it does, or doesn't answer because it
  is suspended or in a debugger, spyc names it by its pid, adds "not answering" if so,
  and leaves the jar to it.
- a jar in a session saved on another machine that shares your home directory. spyc names
  that machine and leaves the jar to it. `spyc -r` lists the session, and `t` there takes
  it over.

### How spyc shows names it didn't choose

Where spyc names a process, a tab or a program, it shows control and invisible
characters escaped, such as `\u{202e}`. It cuts a long name and says how much is hidden.
A path is cut at its front, so you see its end.

### If spyc can't start a jar

A tab whose jar can't start is `not started`, and its screen says why and what to do.
spyc never runs its program outside a jar. Put it right, then press `^a R` in the tab.

- **No `spyc-jar` beside spyc works:** it isn't there, may not run or is another build's.
  Install spyc again, `spyc-jar` with it. If you upgraded spyc while it ran, start it
  again.
- **The directory for jars can't be made, or isn't yours alone.** Mend it, or set
  `$XDG_RUNTIME_DIR` to a directory of yours, or `$TMPDIR` where that isn't set, and start
  spyc again. One whose path is too long for a socket needs a shorter one, set the same way.
  Until then `^a R` ends no program that still runs.
- **spyc's state directory can't be written.** spyc notes each tab's start there. Mend it, or
  set `$XDG_STATE_HOME` to a directory of yours and start spyc again. Until then `^a R`
  ends no program that still runs.
- **The machine is short** of processes, memory, open files or room on disk. Free some.
- When spyc's own copy of `spyc-jar` can't run, spyc uses the one beside it for the
  session, and says so once.
- When `spyc-jar` is only slow to start, tabs and `!` commands wait for it. After a
  minute spyc says so.
- spyc trusts only a directory that is yours alone. On Linux with neither
  `XDG_RUNTIME_DIR` nor `TMPDIR` set, another user can have made `/tmp/spyc-<uid>` first
  or be able to write in it. Then `spyc attach`, `spyc shutdown`, `spyc --jars` and new
  tabs refuse it and say why, until the directory is yours again.

Every tab runs in a jar. `[pane] jars = false` in your config, which turned jars off in
3.0, does nothing. spyc says so once, when it starts, and you can remove the line.

A jar has no time limit of its own: the program runs until it ends or you end it. Only
if you start a jar yourself with `--linger-ownerless-ms` does it end its program once it
has had no spyc for that long. It sends a hangup, and two seconds later it kills the
program's process group.

### After you install a new spyc

The next spyc you start moves each tab's jar to the new build, with the same program
still running. It takes one tab at a time, between an agent's turns, and the tab's output
pauses for a few seconds. A jar that is busy each time spyc asks stays on its build
until the next spyc asks again, and the others still move. If a jar refuses or its move
fails, spyc says why and moves no more: the rest stay on the build they run.

spyc 2.4.0 and older don't restore a session that this version saved. So going back to
one never starts a program a second time beside its jar. This version still restores an
older session, and says when 2.x no longer can:
`saved by spyc 2.x: 2.x can no longer restore it`. When an older save names no program
or jar, as 2.x saves don't, spyc can't check whether the program still runs. It starts
the tab as that spyc did.

### Attach to a session in a jar of its own

spyc can run in a jar too, so it outlives the terminal it was started in. `^d` twice in
the file list, or `^a Space d` in the pane, moves it there, and `spyc attach` connects your
terminal to it. [Detaching and attaching](projects.md#detaching-and-attaching) has the
commands.

**While your computer sleeps** the terminal stays attached. If the session drops it
because `spyc attach` couldn't run for a while, it attaches again by itself once it
runs. If the session doesn't answer then, `spyc attach` waits for it and says so after
20 seconds. Keys you type meanwhile are dropped. If something you typed before, such as a
long paste, was still on its way when the connection broke, it doesn't go on. spyc then says
once how much there was, such as `attached again; 5242 bytes typed may not have been read`,
and `:events` keeps the line. It doesn't say how much was sent but not read, so a paste
under 8 MB, which is all sent at once, can be lost without a word. When a session stops
answering but hasn't dropped your terminal, the screen stands still, with no message,
until it goes on. `^\` ends either wait.

**`^d` twice detaches,** and so does one `^\` on a terminal without the kitty keyboard
protocol, such as Terminal.app. Use `F10` there to open and close the pane. With the protocol, as
in Ghostty and kitty, `^\` opens and closes the pane as usual. `^\` counts only as a key
press of its own, or as the last thing you typed while it connected. If it arrives together
with another key, as can happen on a slow connection, both go to the program, and `^\`
quits some programs. Press it again to detach. A paste that holds the character reaches
the program whole.

If you leave while a very large paste (tens of MB) still waits, because the program
isn't reading, the last line says how much was left. It doesn't say how much was sent
but not read.

## Remote hosts

A tab can run its program on another machine, which spyc reaches over ssh. Name the
machine in `~/.spycrc.toml`, with your name for it first and its ssh alias second:

```toml
[remote.hosts]
buildbox = "buildbox"
```

**`:remote connect buildbox`** connects to it and gets it ready. spyc asks the host what
system it runs, then puts its own `spyc-jar` and `spyc` for that system in its state
directory there, `~/.local/state/spyc/jar-bin`, unless they are there already.

The small `spyc-jar` (about 1.3 MB) goes first, and a tab can start as soon as it is there.
`spyc` itself (about 40 MB) follows behind it, slowly enough to leave room for what you type.
If the connection drops, or you disconnect the host with `D`, the copy goes on from where it was
once the host is back. What needs
`spyc` there waits for it, and says how much has come: a
[folder on the host](#folders-on-a-host), `F`, `L` and the file type in one, and the list of
programs in [`Space h`](#your-hosts-space-h). Each goes on by itself once the copy is there, and
`Esc` gives it up. Tabs, agents with their tools, `gf` and pasted images don't need it.

If the host allows only one ssh session at a time (`MaxSessions 1`), `spyc` goes there before
the first tab starts.

spyc keeps one ssh connection to the host while it runs. It closes the connection when
it quits, when its window closes or when a plain `kill` ends it. After a `kill -9` the
connection stays until it drops, or until the next spyc on this machine connects to a
host.

**You can give up while it connects.** Press `Esc` in the file list, or `Esc` on the host in
[`Space h`](#your-hosts-space-h). Then you can connect again at once. `:q` and `^d` don't wait for
it either.

### If it doesn't connect

A message says how it went, and `:events` keeps it. When it works, the message is
`remote buildbox: ready, linux-x86_64, this build put in <directory>`, or `already in`. It ends
with `spyc's own program follows` while the large copy is still on its way.
Otherwise it says one of these:

- **`can't connect`** and what ssh said. The host, or a jump host on the way, can't be
  reached, or it asks for a password, a passphrase or a yes to its host key. spyc never
  asks you for these. Use a key without a passphrase, or an ssh agent, and run
  `ssh buildbox` once yourself to accept each host key. When ssh gives no reason, you
  may see a jump host's banner instead.
- **`can't connect: no answer within 60 s`** and what ssh said last. If the login waits
  for you to approve it in a browser, the address is there. Run `ssh buildbox` once
  yourself to approve it, then connect again.
- **`can't connect: ssh on this machine didn't answer within 30 s`**. spyc asks your `ssh`
  which options it knows before it connects, and it hung. Try `ssh -V` yourself.
- **`the host didn't answer within 60 s while …`**. The connection is up, but something
  hangs on the host: a program spyc asked there, a disk or a start-up file of your shell.
  spyc can't tell what the host did. As spyc sends its build, it waits 180 s after the last
  of it went. Try again, or look at the host with `ssh buildbox`. The copy of `spyc` that follows
  has the same 180 s, counted from the last of it that arrived. spyc tries that one again by itself.
- **`the connection was lost while …`** and what ssh said, if it said why: the host
  stopped answering, say, or closed the connection. Try again.
- **`the host ended spyc's command while …`**. The connection is up, but the host stopped
  what spyc ran there, as one short of memory may. Try again.
- **`spyc's command failed while …`** and what was said of it. The
  connection is up: what follows is from the host or from the ssh that ran the command.
- **`it runs <system>, and spyc has no build for it`** or
  **`this spyc has no build for …`**. spyc has builds for Linux on x86_64 and ARM64
  and for macOS on Apple silicon. Homebrew and the release tarballs install all of them,
  and apt has the others in a package of its own, `spyc-targets`. A spyc built by Cargo
  or from source has only this machine's ([Installing spyc](../../INSTALL.md),
  [BUILD.md](../../BUILD.md#programs-for-remote-hosts)). If yours doesn't carry the
  host's, it starts nothing there.
- **`the programs for … beside this spyc are of another build`**. spyc was installed
  over an older or newer one, and that one's programs for remote hosts are still there.
  It sends none of them. Install spyc again, with all its archive holds
  ([Installing spyc](../../INSTALL.md)). For a spyc you built, run `make install` and
  `make install-targets`.
- **`restart spyc, then connect again`**. spyc was upgraded, or its file moved, while it
  ran. It sends nothing until you restart it.
- **`can't write spyc's store`** or **`can't run there`**. spyc's state directory on the
  host is read-only, on a full disk or on a disk mounted `noexec`.
- **`… on the host has …, so spyc can't use it in a command`** or
  **`… on the host has a line break`**. The host's `HOME`, `XDG_STATE_HOME`, `XDG_RUNTIME_DIR` or
  `TMPDIR` has a space, a quote, an invisible character or another one that a shell
  reads in its own way. Letters of any language are fine.
- **`spyc won't use its store there: … is a link`** or **`… is not yours`**. spyc's
  state directory on the host, its `jar-bin` or the entry in it is a link or belongs to
  another user. spyc runs and writes nothing there until you remove it.

### What spyc does with ssh and the host

- spyc gives the alias to `ssh` as you wrote it, so `~/.ssh/config` decides the user, the
  port and the jump hosts. spyc reads that file itself only when you add a host, for the names in
  it ([details](#names-from-your-ssh-configuration)), and never your keys.
- `RequestTTY` and `RemoteCommand` there apply to your own logins. spyc's commands take
  no terminal and run as spyc gives them.
- spyc's connection uses none of your port forwards (`LocalForward`, `RemoteForward` and
  `DynamicForward`). So it can connect while your own session has them, and it leaves
  them free.
- It never forwards your ssh agent or X11, even with `ForwardAgent yes` or
  `ForwardX11 yes`.
- Only you can name a host, in your own config files or with `:remote add`. spyc ignores
  one in a repository's `.spycrc.toml` and warns you.
- From its directory on the host spyc runs only this build's two files, and only when
  they are yours alone. It replaces a file that another build left, that is a link or
  that someone else could have written. If others can write in one of spyc's directories
  there, spyc first makes it yours alone.

### Your hosts: `Space h`

**`Space h`**, or **`^a Space h`** in the pane, lists the hosts of this project, then the
others spyc knows. Opening it connects to nothing.

```
  host       address                    state                       tabs       other programs   system
This project's hosts
  buildbox   web.example (192.0.2.14)   connected                   2          1                linux-x86_64
  gpu        192.0.2.31                 not connected
Other hosts
  staging    2001:db8::1:7              lost, trying again in 8 s   1 in web
```

| Key | What it does |
|---|---|
| `j` and `k` | Move from host to host |
| `Enter` | Lists what runs there |
| `t` | Opens a tab there with your shell |
| `c` | Connects to it |
| `Esc` | While it connects, gives that up |
| `D` | Disconnects it |
| `a` | Adds a host: type its name, then what `ssh` is given for it. `Tab` completes that from [your ssh configuration](#names-from-your-ssh-configuration) |
| `P` | Marks it as a [production host](#production-hosts), or clears the mark |
| `x` | Takes it off this project's list |
| `/` | Searches |
| `H` or `F1` | Explains the list |
| `q` | Closes the list |

`H` or `F1` explains the list: what each column means and what each key does. `H` again
lists the pager's own keys, and `Esc` or `q` goes back to the list. Every other list of spyc's
that shows its keys at the top has such a help too.

**`tabs`** counts this project's tabs on the host, and `1 in web` is one of the project `web`.
**`other programs`** counts the programs that spyc started there and that no tab here has.
Another session or machine may have them, or nobody. `Enter` lists them.

**The `address` column is where the host is.** It has the host name you gave: `web.example`
for a host added as `me@web.example`, or the `HostName` your ssh configuration has for a short
name. Its IP address follows in brackets. A host you gave by its IP address shows that. The name
is the same whether the host is connected or not, and spyc connects by it.

For a connected host the IP address is the one your connection goes to. For any other it is the
one `ssh` would connect to. It may come in a moment after the list opens, as may a name from your
ssh configuration: spyc asks `ssh -G`, then looks the name up. You see the name alone when it
isn't found within 5 seconds, or when `ssh` goes through a proxy or a jump host, as such a name
is looked up over there. spyc asks only while the list is open, and saves nothing `ssh` says. In
the reason a connection failed an IP address reads `(address)`.

**In a narrow window** the IP address after a name goes first, then the system. In a narrower one
each host's line says all this in words, such as `3 programs without a tab here`, and `…` shows
where they are cut. The state gets shorter, then a long address loses its middle.

**Each project has its own list**, saved with the session. A host gets on it when you open
a tab there from the project, or add it. `x` on a host that isn't on the list forgets it, if
you added it in spyc. It doesn't change your `.spycrc.toml`, and a host with a tab in this
project stays in view.

**When you disconnect a host**, its tabs stay and their programs run on. spyc asks first,
and says how many tabs that cuts off, and whether a [file list](#folders-on-a-host) of the
host stays open too. If that changes before you answer, `y` asks again. Each tab then says that
you disconnected the host, and its label says `[disconnected]`. Nothing connects the host again
until you do, with `c`, `:remote connect`, `^a R` on one of its tabs or a new tab there. Then each
tab has its program back. If you close such a tab meanwhile, spyc can't end its program and says so.
A disconnect lasts as long as this spyc: after `:upgrade`, or `spyc -r`, the tabs connect to their
hosts again.

**`Enter` on a connected host lists the programs spyc started there**, each with who has it,
its project and its directory.
`q` goes back to the hosts. spyc asks each connected host once when you open the list. A
host that doesn't answer in time says so on its own row, and holds up nothing else.

| It says | What `Enter` does |
|---|---|
| `in a tab here` or `in a tab in web` | Goes to that tab |
| `no tab has it` | Opens it in a tab: the same program, never a second one |
| `open in another spyc` | It is another session's, even while that one has its host disconnected. Brings that session's tabs here, as `:attach tab` does. spyc asks first if a terminal has the session open |
| `open on another machine` or `open in another terminal` | Nothing: leave it there first |
| `started from elsewhere` | Nothing: only the machine that started it can open it |
| `has ended` | Nothing |

`:remote list`, `:remote connect`, `:remote disconnect`, `:remote add`, `:remote remove` and
`:remote production` do the same without the list.

**A name given another address while it is connected**, by `:remote add`, `:remote remove`
then `:remote add`, or an edit of `[remote.hosts]`, goes to the new address from then on: a new
tab, a mark, a listing, `^a c`, a file you open and an agent's tools there. The tabs open on the
old machine run on, and spyc says which machine that is:
`remote studio is now 10.0.0.2; 1 tab there still runs on 10.0.0.1`.
They stay with that machine for as long as this spyc runs. If its connection drops, they are
taken back from there. Closing one ends its program there, an image you paste goes there, and
`:remote disconnect` ends that connection too. `^a R` ends the program there and starts it on
the new machine.

A saved session names the host, not its address. So if you restart spyc while such a tab is
open, the tab asks the new machine, says that it has no record of the program, and starts
nothing. Give the name its old address again and restart spyc to have the tab back.

### Names from your ssh configuration

When you add a host, `Tab` completes what `ssh` is given for it: the names of the `Host`
lines in `~/.ssh/config` and in the files it includes. Lines for several hosts, with `*`,
`?` or `!`, are left out. Several matches show in the status line, and `Tab` steps through
them.

spyc reads those files when you press `a`, or at your first `Tab` when you type
`:remote add` yourself. It keeps nothing but the names, and forgets them when the prompt
closes. It writes nothing there. If a file can't be read there are no names from it, and you
type the alias yourself.

### Production hosts

Mark a host as a production host, so that you don't end something there by habit. In your
own `.spycrc.toml`:

```toml
[remote.hosts.shop]
alias = "shop-prod-1"
production = true
```

For a host you added in spyc, press `P` on it in `Space h`, or type
`:remote production shop`. `P` again, or `:remote production shop off`, clears the mark. For
a host that your configuration names, set the mark there. One you set in spyc stays until you
clear it, even if your configuration names the host later. A repository's `.spycrc.toml` can
neither set nor clear a mark. If you rename a marked host in your configuration or take it out,
a tab you have open there keeps its mark.

```
─[1]  web ─▲[2]  sh@shop ── shop:~/ ──────────────────────────────────────
```

**You see it** by a lavender `▲`, or one in reverse video when there is no colour. Each tab on
the host has one before its number. With too many tabs for the width, only the tab in front
keeps it. While such a tab is in front the pane's divider is lavender too. An agent there has a `▲` on
[the agent board](projects.md#the-agent-board), and a file you open from the host has one before
its title. The host's row in `Space h` says `production`.

**spyc asks once, naming the host,** before it:

- closes a tab there (`^a x`) or restarts one (`^a R`), even one whose program has ended;
- disconnects the host (`D`), even with no tab on it;
- closes a project with a program there (`Space x`), or quits (`:q`, and `Q` in its message).

`:remote remove` doesn't forget a production host while it is connected.

The mark does nothing else. `^d` leaves the programs running as always, and what you type goes
straight to them. An agent on the host can do what one on any other host can, no more and no
less ([its tools](#spycs-tools-for-an-agent-on-a-host)).

## Tabs on a remote host

**`:tab @buildbox claude`** opens a tab whose program runs on buildbox, in your home
directory there. **`:tab @buildbox`** runs your own shell there. spyc connects first if
it has to. A startup tab does the same with `host` ([details](../config/remote.md)).

The divider shows `buildbox:~`: the host, then the directory the program started in.

If a tab's directory on the host is gone, or your user there can't go into it, the tab starts
in the project's directory there, which the host's
[`map`](../config/remote.md#files-you-open-from-a-host-map) names, or else in your home there.
The tab and a message say which one it took, and the tab keeps that one from then on.

The program runs in a jar on the host, so it runs on when the connection or spyc ends.
Its environment is the host's. spyc adds a terminal type, `xterm-256color` with true
colour. Where it can give the tab [its tools](#spycs-tools-for-an-agent-on-a-host), it also adds
`SPYC_MCP_SOCK` and `SPYC_PANE_ID`, by which an agent there finds them.

A tab that prints a lot holds up what you type less often than it did, which you notice on a slow
connection. In return, a tab that comes back after the connection dropped can take some seconds
more to show its screen there. If your terminal has another size by then, lines that a program
moved the cursor to write can look out of place in its scrollback. `^c` stops a flood of output on a slow connection within seconds. On a fast
connection to a distant host, a very large file takes longer to print than it could.

On a slow connection, a tab with a long scrollback stays connected. spyc keeps a copy of each
tab's screen on the host, and sends a new one only when the connection has shown that it
carries one that size within a few seconds. Otherwise the tabs there would wait behind it, and
show `detached` over and over. What the tab printed since its last copy stays on the host, up
to 6 MB, and a tab that comes back shows it again, which takes longer on a slow connection.
A connection that suddenly gets much slower while a copy is on its way can still drop the tabs
there once. They come back, and no copy that size goes again for ten minutes. Then spyc tries
one, as the connection may be fast again. If it is still too slow, the tabs there can drop
once more, and spyc waits longer before each next try, up to six hours. It tries in the same way
when no copy has yet shown how fast the connection is, as with a tab that prints a lot from its
start. A key typed just as
they drop may not arrive, and spyc says so.

Some things don't work for a remote tab:

- Its paths are the host's, so the keys that open one [show the host's file](#files-on-a-host),
  which you can only read.
- An agent there has only [a part of spyc's tools](#spycs-tools-for-an-agent-on-a-host).
- It can't become a background task.

Nothing of a remote tab ever runs on this machine, whatever state it is in.

### What a tab shows while it waits

A tab that starts or comes back shows how far it has got, once that takes more than half a
second. You see this on a new tab, on `^a R`, after `:upgrade` or `spyc -r` and after a lost
connection:

```
 Taking this tab's program back from its jar on buildbox…  8 s

 ✓ logging in with ssh                            0.9 s
 ✓ asking what it is: Linux x86_64                0.3 s
 ▸ sending spyc-jar, 1.3 MB before compression       5 s
```

- **The steps.** A tick is a step that is done, with the time it took. `▸` is the one under
  way, with its seconds, and the longest it can last where spyc knows that.
- **The bar** fills while spyc copies `spyc-jar` to the host, which it does once for each new
  build. It counts the bytes that `ssh` has read. `ssh` compresses them on the way, so fewer
  go over the network, and a few of those counted may not have arrived yet.
- **The small pepper** moves while the host answers. When no answer has come for 5 seconds, it
  stands still and the tab says how long ago the last one came.
- **`still held by spyc 4242 on laptop`** names the spyc that the program was connected to
  last, with its process id. After a lost connection the jar can take up to 10 seconds to see
  that it has gone. spyc asks again at least twice a second until then.
- The last lines say when spyc tries again and what `^a R` and `^a x` do.

The copy goes to a host once, for all its tabs. It goes on when you press `^a R`, and when you
close a tab while another one waits for that host. It ends when no tab waits for it any more.

A tab on this machine shows the same when its start takes long.

### A new tab from a folder on a host

When the file list shows a folder on a host, `^a c` opens the tab there, in that folder. The
question says where before you press `Enter`: `pane command on buildbox:~/src/app:`. From the
pane, it goes by the column you were in last. The tab is a remote tab like any other, so spyc
connects first if it has to, and what you type meanwhile goes to the program once it runs.

- **`^a c`** asks for the command. `%` is the file under the cursor, by its whole path on the host. As
  in a folder here, an empty command opens nothing.
- **`^a C`** then asks for the folder, with the one shown filled in. You type it as at `:cd`
  ([Folders on a host](#folders-on-a-host)): the path is the host's, and **with a colon first it
  is on this machine**, and so is the tab: `:~/src`. `shop:/srv` opens the tab on another host,
  also from a list here. With nothing typed it is the folder shown.
- **`F9`** opens `claude --resume` there.
- **`:tab claude`**, with no host, opens a tab there, and `:tab` alone your own shell.

A Lua script is different: `:tab` in one needs its `@host`, and its `resume_pane` starts on this
machine.

### Close, restart or leave a remote tab

- **`^a x`** ends the program on the host. It asks first while the program may still run
  there, whatever the tab shows. So do `Space x` and `:q`.
- **`^a R`** ends the program and starts it on the host again. It also starts one that
  has ended, but it doesn't name what the last program left running there.
- **`^a F`** opens another tab on the host with the same command. It doesn't when the
  command gives an agent a prompt, since the copy would send that prompt again.
- **`^d`**, `:upgrade`, `:detach project` and `:detach tab` leave the program running,
  and the session that has the tab next takes it back. That is so for a tab still
  waiting for its host too.
- **`:q`** ends the program, and `spyc -r` starts the tab on its host again. If your
  settings don't name the host yet, the tab says so, and it starts once they do. If its
  program may still run there, or the host is a [production host](#production-hosts), it
  waits for your `^a R` instead.

If a key you typed is still on its way to the host, or a dropped connection kept it
back, `^d` and the others ask first or are refused. For a key that is already lost,
`:detach` says so once, and goes ahead when you type it again. But `:detach tab` always
refuses a tab that has stopped asking its host while the program may still run there. Use
`:detach`, then `spyc attach`. spyc can't see whether the program has read what reached its
jar on the host, so it says nothing about that.

### Quit when a host can't be reached

- The quit says that the host was unavailable and likely still has running jars, and for
  which tabs. `spyc -r` takes such a program back and doesn't start another.
- While a tab waits for its host, `:q` and `Space x` tell you so when they ask. `Space x`
  ends the program only if the host can be reached again. `:q` doesn't wait for that
  host: it stops trying it and leaves the program there.
- While a connection stands still, the quit waits for it about 10 seconds at most, however
  many tabs and hosts you have. `^d` and `:upgrade` wait too, for a tab you have just closed,
  and for as long as `ssh` tries.
  spyc says which host it waits for. `^c`, at any time, leaves that host as it is, and so
  does the end of spyc after a crash. When spyc stops waiting, it says that the host was
  unavailable and likely still has running jars. What runs on this machine ends all the
  same.

### When the connection stops or drops

This can happen when the laptop slept, the VPN went or the Wi-Fi changed. The tab comes
back by itself once the host answers, with the same program and its whole screen. Until
then the tab says that the link dropped, and its label says `[host away]`. Once the host
answers, the tab says that instead, and shows each step until its program is back.

- `ssh` can take 45 seconds to see that a connection has gone. spyc then tries the host
  again after a second, and later every 30 seconds, once for all the tabs there.
- What you type meanwhile is kept and sent once, when the tab is back.
- What was on its way as the connection stopped may be lost. A message says how many
  bytes, and spyc sends none of them again.
- `^a R` meanwhile asks first, as it does for a live tab. Then it ends the program and
  starts it again once the host answers.

**The host would ask for something**: a password, a key's passphrase or whether you trust
its key. spyc never asks you for these and doesn't try again by itself, and the tab says
so. Log in to the host with `ssh` in a terminal, or unlock your key, then press `^a R` on
the tab. That only tries the host again, and ends nothing. The tab does the same when the
host's key has changed: `ssh` in a terminal says whether it is that or a key it never saw.

**The program ended or was taken meanwhile.** spyc doesn't start it again or take it back.
If it ended, the tab shows that, and `^a R` starts it. If another spyc or `spyc attach`
has it, it stays with them, and the tab says so.

**The host can't be reached** when spyc restores or restarts a tab. The tab says so, with
`ssh`'s own words and what they mean where spyc knows it: an address that isn't found, for
example, often means that the VPN is down. It says when the next try is, and
keeps trying for as long as it is open. Nothing starts in its place. A new tab says why
and stays `not started`.

**The answer to a start is lost.** The program may have started, so the tab says that it
may be running there, and asks the host. It takes the program once the host says that it
runs. It starts another only once the host says that it never ran or has gone.

**The host only restarted.** `spyc -r` does as it does for a tab here: a shell or an
agent starts again, and a command's tab comes back ended.

### When the host can't say what happened to the program

spyc starts nothing. The tab ends as `jar unreachable` and says why:

- The host has no record of the program, for example because its name now leads to
  another machine or its files are gone.
- It is another machine that shares the first one's home directory.
- The jar there was killed, and the program runs on without it.

`^a R` then asks before it starts another copy, which may run beside the first. Until
you do, each `spyc -r` looks again, and takes the program back if the host has it after
all. If `^a R` or `^a x` was already asking you something when the tab came to this, the
question goes, because it was about a program on its way back. Press the key again.

### An agent that was given a prompt

An agent with a prompt on its command line gets the prompt once, as it does on this
machine ([details](projects.md#tabs-that-were-given-a-prompt)). When its program has
gone, the tab comes back unstarted. `^a R` asks, then starts it, and sends any prompt
again. For a remote tab this holds for Codex too.

### If you go back to spyc 3.0

A 3.0 spyc that opens the session leaves the tab unstarted and says where its program
may run. If it then saves the session, the tab's host is lost. After that `^a R`, there
or in a later spyc, starts the command on this machine.

### Files on a host

The paths a remote tab prints are its host's, and the keys that act on a path act on the file
there:

- **`gf`**, **`gF`** and a path picked with **`^a u`** read the file from the host and show it
  in the pager as `buildbox:/srv/app/src/a.rs`, at the line printed with it. A relative path
  starts from the folder the tab's program is in, and from no other: when that can't be told, as
  once the program has ended, only a path from `/` or `~/` can be read. `gf` and `gF` do the same
  here, and take the newest path that is a file, so
  the folder in a shell's prompt doesn't get in the way. When a newer file there can't be read
  by your user, they open the older one and say which they passed by. They say so too when
  they pass by a newer relative path whose folder can't be told, or one with characters that
  don't show, such as a name that isn't UTF-8.
- **`J`** offers the tab's newest path as `buildbox:/srv/app/src/a.rs:12`. You can type one too,
  for [any of your hosts](#your-hosts-space-h) that spyc is connected to, even one with no tab:
  `buildbox:/etc/hosts`,
  `buildbox:~/notes.md`, or `buildbox:src/a.rs` from the active tab's folder (from your home
  there when the tab isn't on that host). A folder, or `buildbox:` alone for your home there, opens
  in the list.
  A path with no host is on the machine that the list is on
  ([Folders on a host](#folders-on-a-host)). When the list is on a host and the tab is
  here, `J` offers the tab's path with a colon in front, `:~/src/a.rs`: it is on this machine.
- **With a [`map`](../config/remote.md#files-you-open-from-a-host-map)** that names a file here
  which is there, that file opens instead, as at a local tab, so you can edit it. Without one,
  spyc never opens a file here that only has the same path.
- **The file is only read.** `v` and `p` in the pager are refused, and `s` saves the text it
  shows here (a binary file's hex dump, and only the first part of a long one).
  spyc doesn't write to the host, and doesn't notice when the file changes: open it again.
- **A picture** (a PNG, JPEG, GIF or WebP) fills the screen, as
  [one here does](browsing.md#see-a-picture), and its last row names it by its host. `y` copies
  the picture, `b` shows it as text and `s` saves a copy where spyc runs. `Y` copies its
  path with the host in front, `buildbox:/srv/app/a.png`. `o` is refused, as the file isn't on
  this machine. spyc keeps the picture in memory only, so nothing is left of it here once you
  close it.

The prompt row says what it waits for and on which host, and `Esc` gives up, while the file
comes. After 30 seconds without the whole file, spyc stops by itself. It reads the first 5 MB
of a file, and the title says so when there is more. A picture is read whole, up to 64 MB as
here, and may take longer: the prompt row says how much of it has come, and spyc stops once
nothing more has come for 30 seconds. One that is larger, cut short or broken isn't shown, and a
message says why.

On a host that is a Mac, a file can be [in iCloud only](browsing.md#files-that-arent-on-your-mac).
The host fetches it first when you open it. The prompt row then says
`waiting for the host to fetch` with the file's size. The host doesn't say how far it is, so spyc
doesn't either, and it waits for as long as the fetch takes. **`Esc`** gives up at once; the Mac may
still finish the fetch. If the host can't fetch the file, spyc says so and shows its reason.

A large file shows as soon as it has
come, and gets its colours or its laid-out view behind, as
[one here does](pager.md#a-large-file). A link is followed. A folder, a device, a pipe, a socket or a link that leads nowhere is named as
that and not opened, and so is a path that isn't there. If a start-up file of your login
shell there (`.zshenv`, `.bashrc`) reads all of its input, it takes what spyc asks too: spyc
then says so and opens nothing. A path with characters that don't show isn't asked for.
While spyc has no connection to the host these keys say so, and work again once it is back. After
`D` in `Space h` that is when you connect the host again.

Other keys at a remote tab:

- **`^a s`** types the host's path for what you selected in a list on this machine, by the `map`.
  A file the map doesn't cover has no path there, so it is refused. From a list on a host it types
  [the path there](#send-the-path-of-a-file-on-a-host). A prompt template (`:prompt`) does the
  same.
- **`^a F`** opens another tab on the same host, in the folder the first was started in.
- **`!`** runs in the list's folder on this machine, and the previews and `e` are of the list's
  files, whichever tab is active. To run something on the host, use a tab there.
- **`^a g`** lists no images there: the record they are read from is on the host.

### Paste an image to an agent on a host

An agent on a host can't read the clipboard of this machine. So when you press its paste key
(`^v`, and for Codex `Ctrl+Alt+V` or for Antigravity `Alt+V`) with an image on your clipboard,
spyc sends the image to the host and pastes its path there into the agent, such as
`/run/user/1000/m…/i…/….png`. The agent doesn't get the key then. With no image on the
clipboard it gets the key as ever, and nothing is sent.

- **The tab must be one you opened with the agent**, such as `:tab @buildbox claude`. When you
  type `claude` into a shell on the host, spyc can't tell that it runs, and the key goes to it.
- **While it is on its way** the prompt row gives its size and its host. **`Esc`** gives it up.
  So does `Enter`: your message goes without the image, as the path would come too late for it.
  One image goes at a time for each tab, and a second paste key does nothing until then.
  What else you type goes to the agent at once, so the path comes after it.
- **If the agent asks you something** when you press the key or as the image arrives, the path
  isn't pasted, as it could answer the question. The same goes for Claude while its input box isn't
  on the screen. The image is removed there and spyc says so. Answer, then press the key again.
- **You can go to another tab.** The path goes to the tab you pasted in, unless you closed it or
  started its program again.
- **20 MB is the most it sends**, counted as a PNG. A slow link takes as long as it takes.
- **If the link drops**, the agent gets nothing and spyc says so. Press the key again once the
  tab is back. The host removes what had come once it sees that the link has gone. That is
  most often at once, but can take it hours when this machine slept or changed networks. While
  there is no connection spyc says that too, and doesn't make one for this.
- **Press `Enter` or `Esc` before spyc has read the clipboard**, and the agent gets no paste key
  either, even with no image there.

The images are in a folder of the tab's own that only your user on the host can open, under
names nobody can guess. They go when you close the tab, start its program again with `^a R` or
leave spyc, and **when the link drops**. So an agent that opens the file only later may not find
it: paste the image again. Until then they take up room on the host, often in its memory
(`/run/user`). So a tab keeps its last 20 images there, or fewer if they pass 100 MB. The oldest
go first.

The setting `preview_pasted_images` has no say in this: it is about the copies that the preview and `^a g` show.

### Folders on a host

`:cd buildbox:/srv/app` shows that folder in the column you work in, and `:cd buildbox:` your home
there. The top line then says `buildbox:/srv/app`, and `[read only]` beside it: spyc looks at
files there and changes nothing. A [production host](#production-hosts) has a `▲` before that.

With two columns the top line is about the one you work in. If the other one is on a host, that
stands dimly over it: `buildbox:/srv/app`. With less room the path is cut from its start
(`buildbox:…/app`), and with too little nothing is shown, as what the line says of your own column
comes first. Over the left column there is seldom room, as the line starts there. The left column's
host then stands at the right end of the line, with a mark that points to its column:
`< buildbox:/srv/app`. A second column at full height has no top line. Go to the other column to
see where it is.

The host is one of [yours](#your-hosts-space-h). When it isn't connected, a `:cd` that names it
connects it, as `c` in `Space h` does. An unknown name is refused with the `:remote add` that adds
it. A file or folder here that is really named `buildbox:` comes first, and `:cd ./buildbox:`
always means that one. A relative path (`:cd buildbox:src`) starts from your home there.

**While the list is on a host, the paths you type are that host's**, as if you had logged in there:

| You type | You go to |
|---|---|
| `~` or `Home`, `:cd`, `:cd ~` | Your home on the host |
| `:cd ~/src`, `:cd /etc`, `:cd ../lib` | That folder on the host |
| `J` and a path | The same. For a file, its folder with the cursor on it |
| `:cd shop:/srv` | A folder on another host |
| `:cd :~/src`, `:cd :/tmp`, `J` and `:~/src` | That folder **on this machine**: the colon in front says so. `:cd :` alone is your home here |

The folder that `^a C` asks for is read in the same way.

- The colon means this machine in a list that is here too, though you don't need it there.
  `:cd :src`, with no `~` or `/`, starts from the last folder here that the column was in. In a
  list that is here, `:src` is the name it looks like. On either machine `:cd ./:src` opens a
  folder that is really named `:src`.
- A variable such as `$HOME` is this machine's, so a path on a host that has one is refused, and
  so is another user's home, `~bob`. A folder whose name looks like that opens from the list, by
  its name when the list shows it, or with `./` in front: `:cd ./$HOME`. It also opens by its
  whole path after the host's name, as `yd` copies it: `:cd buildbox:/srv/$HOME`.
- `Tab` completes the names in the folder you look at, also in the command of a new tab. It
  doesn't ask the host for others, and says so. After the colon it completes from this machine's
  disk.
- These don't connect the host. When you have disconnected it, they say how to connect it.
- A path you don't type is this machine's: a `jump` line in your
  [keymap](../config/keymap.md), and what an agent or a script asks for. So is the folder in
  `:project` and `Space n`, as a project is always here. A colon in front does no harm there.
- **Nothing is made on a host.** `c`, `M`, `+` and `O` in a list here refuse a path with a host's
  name in front, `buildbox:notes.txt`. If you want a file here by that name, type
  `./buildbox:notes.txt`. There too `:~/notes.txt` is on this machine.

- **What works:** moving the cursor, `/`, `=`, the masks and sorting, going into folders and up
  again, and `''` to go back. `Enter`, `e` or `v` on a file shows it in the pager,
  [read only](#files-on-a-host), and a picture as a picture. `F`
  [finds a file by its name](#find-a-file-on-a-host).
- **Copying a path** puts the host in front: `yf`, `yd` and a drag with Ctrl held give
  `buildbox:/srv/app/a.rs`. Paste it at `J` to come back to that file or folder, or after `:cd` for
  a folder. The host has the name you gave it in spyc: `scp` takes such a path only if `ssh` knows
  the host by that name too. `J` doesn't take a name with characters that don't show or with a
  space at its end, and with a
  [`map`](../config/remote.md#files-you-open-from-a-host-map) it goes to the file or folder here
  that the path maps to. A plain drag copies the names alone.
- **`L`** shows the [long listing](browsing.md#see-sizes-and-details) as it does here: with the names of owners and groups
  that the host gives, and the times in this machine's time zone. On a folder it shows the tree of
  its sizes, once the host has counted them. Until then the title says how many files it has
  counted, and `Esc` ends the count there too. After a minute or 2 million entries the host stops counting, and of a very
  large tree only the upper folders are listed: the view says so. **`:filetype`** says what the file
  under the cursor is. Of a file that [isn't on the Mac](browsing.md#files-that-arent-on-your-mac)
  they say `not on that Mac`, and `:filetype` how much there is to fetch. Both only read, so
  nothing in these views deletes, edits or opens a file there.
- **To come back here:** `:cd :~` or another path with the colon, `''`, a mark, `` ` `` for the
  start folder, or `Space p` for the project's home.
- **`^s x` and `^s r`** close a second list that is on a host and open it there again, with its
  row, filter, masks and sorting. It doesn't connect the host: if there is no connection,
  `^s r` says so, and works once there is one.
- **Marks:** `ma` marks the folder and the entry under the cursor, and `'a` goes back there from
  anywhere, in the column you work in. It connects the host if need be, as `:cd` with its name
  does. If the entry is gone, the cursor is at the top. The mark keeps the host's name, not its
  address: if you remove the host and add another by that name, `'a` goes to the new one. `:marks`
  lists the mark as `buildbox:/srv/app`.
- **A new tab** [opens on the host](#a-new-tab-from-a-folder-on-a-host), in the folder shown.
- **What is refused:** each key and command that would write, delete, copy, pick, run a program,
  use git or pin with harpoon. It says so in one sentence and does nothing,
  also not to a file here that has the same path. So does `s` in a pager, as it saves beside the
  list.
- **What goes by a folder here** goes by the last one the column was in: what your
  [session](projects.md) keeps, the folder of a tab a script opens, and the second column's.
  A session that you leave on a host opens again in that folder, and connects nothing.
- **When you disconnect the host**, the column keeps the list it has. Its folders open again once
  you connect the host, `:cd` there by its name or go to a mark there. `''` alone doesn't
  connect it. If spyc asks before it disconnects, it names the file lists that stay open.
- **An agent's tools** don't read the host. `get_spyc_context` says which folder you look at, and
  a search needs a `root` of its own.

On a host that is a Mac, a dim `⇣` after a name marks a file or a folder that
[isn't on that Mac](browsing.md#files-that-arent-on-your-mac). To show the mark fetches nothing. If
you go into such a folder, the host fetches the names in it, and spyc waits 30 seconds for them as
for any folder. The mark goes once the file is there and the list is read again.

The list is read when you go to a folder and never by itself. `:cd .` reads it again. While a
folder is on its way the old one stays in the list, the prompt row says what it waits for and
`Esc` gives up. After 30 seconds spyc stops by itself. A folder that is gone, that your user
there can't read, that isn't one, or whose link leads round in a circle is named as that, and so
is a lost connection: none of them shows as an empty folder. Of a folder with more than 50,000
names the first 50,000 are listed, and a message says so. A name with characters that don't show
is written with escapes, such as `\u{1b}`. Its folder still opens, but such a file isn't asked for.

### Send the path of a file on a host

In a list on a host, `^a s` types the path of the file or folder under the cursor into the tab, as
it does here:

| The tab is | What it gets |
|---|---|
| on this machine, or on some other host | `buildbox:/srv/app/a.rs` |
| on that host | `/srv/app/a.rs`, whole even when the tab is in `/srv/app` |

- Two of your names for one address are the same host. If the name has been given another address
  since the tab started, the tab is on some other host.
- A `map` changes nothing here: you get the file on the host, not its copy on this machine.
- A folder ends in `/`. A path with a space or another special character is in quotes, so a shell
  takes it as one word and runs nothing in it.
- A name with characters that don't show, such as a line break, isn't typed, and spyc says so.
- `:prompt` and the keys for your [prompts](../../CONFIGURATION.md#prompt-templates--prompts)
  write the path in the same way.
- `^a P` is refused there, as it sends what is in a file and not its path.

### Find a file on a host

In a list on a host, `F` finds files and folders by some letters of their path, as it does here.
It looks below the folder shown, on the host, and the names appear as they are found. `Enter`
shows a file in the pager, as in the list, and goes into a folder, whose row ends in `/`. While
the host is still searching and no name fits what you typed, `Enter` does nothing. `Esc`
closes the finder and stops the search on the host too.

- It only reads the names of what is there, and opens no file. So it doesn't know what your
  `.gitignore` leaves out, and shows those names too. Hidden files and folders are left out.
- Folders that builds and package managers fill, such as `node_modules` and `target`, are searched
  last.
- It stops after 50,000 names, sooner if the paths are very long, or after 25 seconds. The
  title then says `only the first 50000 names` or `stopped after 25 s, not all names`. Go to
  a folder further down to see the rest.
- The title also says how many folders couldn't be read, as your user there may not or, on a Mac,
  as they are only in the cloud. It says too if the connection was lost
  before the end. What was found until then stays.
- It doesn't go into a link to a folder. It doesn't connect the host either: if there is no
  connection, it says so.

### spyc's tools for an agent on a host

An agent in a remote tab can use a part of spyc's tools. It needs spyc's entry in its own
settings on the host, as an agent here does: spyc doesn't put it there yet, so run
`spyc --install-agents` there once, with a spyc installed on that host. Then:

- **It reports its turn**, and its tab's dot follows, as a local agent's does. Its
  notifications come one every five seconds at most for each tab: those in between are joined
  into one, which says how the tab stands by then.
- **It claims files** for its own tab, lists and releases its own claims and waits for others'.
  Of another tab's claim it learns only the paths your `map` gives. A claim with a wildcard
  needs the whole path on the host (`/srv/app/src/*`), and one that spells a host
  (`gpu:/srv/app`) is refused.
- **It reads and searches files here**, and asks git, only in the directories the host's
  [`map`](../config/remote.md#files-an-agent-there-may-read-map) names. With no `map` it is
  refused.

Every other tool is refused: it can't change or delete your files here, start a program, steer
spyc, type into a tab, or name another tab. git's answers leave your filters out, as git-lfs's
is a program: a file that has one shows as it is on disk, and the answer says so.

What runs as your user on a host can use the socket of any of your tabs there, so all the
agents on one host are trusted alike: one that means harm could report or claim for another of
that host's tabs, though never for a tab on another host or here.

It reaches spyc through the ssh connection, by a socket on the host that only your user there
can open. The socket goes when the tab closes or spyc ends. When the link drops, the tab that
comes back has a new one, and the agent finds it by itself. A tab starts without the tools
where the host allows a connection one session only (`MaxSessions 1`), and `mcp.log` in spyc's
state directory says why. They are tried once in a start; `^a R` tries again.

## Quick Select — labelled overlay picker

**`^a u`** puts a label of one or two letters on every URL, file path, Git commit and
IPv4 address that the pane shows. Type a label to use what it is on. The idea comes from
[WezTerm's Quick Select](https://wezterm.org/quickselect.html).

- **A lowercase label** copies the text to the clipboard and closes Quick Select.
- **An uppercase label** opens it:
  - a **URL** in your system's handler (`open` on macOS, `xdg-open` on Linux)
  - a **path** in the file list: spyc opens a directory, and for a file goes to its
    directory with the cursor on it. A `.`, `?` or `!` right after the path is taken for the
    sentence's, unless there is a file whose own name ends that way. In a tab on another host,
    [the host's file](#files-on-a-host) opens in the pager, or as a picture if it is one
  - a **commit** in the pager, in the view that `gd` uses, where `|` changes the layout
  - text from a **pattern of your own**, through the `url` you gave that pattern
  - anything else, such as an IPv4 address, is copied, and a message says so
- **`Ctrl` with a label** types the text into the tab, as a paste with no Enter after it, so you
  can go on typing. For a label of two letters, hold `Ctrl` for either. Nothing is typed while an
  agent asks you something, since the text could answer it, nor at Claude while its input box isn't
  on the screen, nor at any other program while the cursor is on one of a list of numbered choices.
  A message says so. A program that waits for one key, such as a `[y/N]` in a shell, isn't known to
  ask, and takes the text as it takes any paste.
- **`q`** or **`Esc`** leaves without doing anything. So does the tab closing, or another one
  coming to the front.

What is nearest to the cursor gets the shortest labels, or what is nearest to the bottom when the
program hides its cursor. A label has two letters only when there are more than 23 different texts,
and then only the farthest ones do. A text shown in several places has the same label at each.

A URL that is too long for one row is found whole when the terminal wrapped it. A program that
breaks its lines itself, as Claude does with long ones, leaves no sign of it, so such a URL ends at
the end of its row. A bracket after a URL, as in `(https://example.com/a)`, isn't taken with it
unless the URL has the opening one too.

`^a u` labels the live tab, so leave the tab's history first. Press `Esc` in the pane,
or `^a j` and then `Esc` from the file list. spyc reminds you if you don't. When an
agent scrolls its own full screen, scroll there and then press `^a u`.

At the bottom of a Codex or Antigravity tab, what you are typing, the line under it and
a question about approval get no labels.

### Add patterns of your own

Add them to `.spycrc.toml`:

```toml
[[scan.patterns]]
name = "jira"
regex = '[A-Z]+-\d+'
url = "https://example.atlassian.net/browse/{}"   # optional
```

An uppercase label puts the text in place of `{}` and opens the result. Without a `url`,
it copies the text and says so. spyc leaves out a pattern whose `regex` is wrong and
warns you. A typo never keeps spyc from starting.
