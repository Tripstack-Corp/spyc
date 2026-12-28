# The agent pane

Part of spyc's [feature reference](../../FEATURES.md). The terminal below the file list, its tabs, and the ways text moves between it and spyc.

## Split pane with multi-tab pty

The bottom half of the terminal hosts a fully independent pty — by
default, it runs `claude` (the Claude Code CLI). This is the core of
spyc's workflow: browse files above, talk to Claude below.

The pane is a terminal in its own right, not a pass-through to the host. A
program that redraws in one go is shown once the redraw is finished, and a
program that asks what the terminal supports gets answers about the pane, not
the host, so claude's and brew's redraws don't flicker even in a host terminal
that can't do this itself. The pane doesn't offer image protocols or OSC 52
clipboard writes. How it answers:
[docs/architecture/panes.md → "Answering the child's queries"](../architecture/panes.md#answering-the-childs-queries).

- **^\\ / F10** toggle the pane open/closed
- **F9** open pane with `claude --resume`
- **^a j / ^a k** switch focus between the file list and the pane
  (`^w` also works as an alias for `^a`)
- **^a s** send the current selection (file paths) to the pane as stdin,
  anchored on that pane's working directory, read at the moment you send.
  A path under it goes out relative, so an agent working in its own
  worktree can open it as typed. Anything else goes out absolute, never
  `~`-collapsed. If the pane's directory can't be read, every path goes out
  absolute. A directory goes out with a trailing `/` (`src/`, `./`); a
  symlink to one goes out without it.
- **^a ↓** send a literal `^a` to the pane — the prefix is otherwise
  unreachable by the child, but Claude binds `^a` (e.g. to expand notes),
  so this is the tmux-style "send-prefix" escape hatch
- **^w ^w** or **^w ↓** send a literal `^w` to the pane: a shell's word
  erase, or an agent's delete-word. To type `^w` straight through instead,
  set `ctrl_w_prefix = false` under `[pane]`: while the pane has the
  keyboard `^w` is then an ordinary key and `^a` the only prefix. From the
  file view `^w` still arms the prefix, since no program there could receive
  it
- **^a Esc** send a plain `Esc` to the pane, on any terminal: the way to
  interrupt a working Claude whose vim-mode `Esc` spyc blocked (see
  [Claude's vim mode and `Esc`](agents.md#claudes-vim-mode-and-esc))
- **^a P** pipe file contents of the selection to the pane
- **^a i** pipe inventory file contents to the pane
- **^z** suspend/resume the pane's program — an agent (claude/codex/…) or any
  other command (`htop`, `vim`, a long build) — with 💤 on the divider while
  it's stopped. If the program can't be told, the tab stays as it was and spyc
  says why. Detaching, `:upgrade` and `spyc -r` leave it stopped and the tab
  says so when it comes back, so `^z` wakes it. spyc stops it itself rather than passing the key on, because a
  full-screen program ignores a forwarded `^z`. The one exception is a
  **shell** tab (`zsh`, `bash`, `sh`): its `^z` goes to the shell, so job
  control still backgrounds the foreground job
- **^a + / ^a -** grow or shrink the pane
- **^a z** zoom the **active** region (toggle fullscreen). Pane focused →
  the pane fills the screen (list collapses to 0 rows, `[ZOOM]` on the
  divider) and a single spyc status line stays at the top (status, or
  flash / chord-arming / prompt when active). List focused → the list fills
  the screen with the pane **tab bar kept at the bottom** (`[ZOOM]` in the
  top status bar); from there `^a <n>` fullscreens that tab, and creating a
  new pane reveals the split. Focus stays where it is, `^a j` / `^a k` are
  inert while zoomed (only `^a z` exits), and the prior split is restored on
  un-zoom.
- **Agent-activity dots** — each **agent** tab shows a live dot in the
  divider, and so does any tab whose program reports its own status (OSC 7501):
  - a pulsing **`●`** (an orange-to-spark breath) while it's working;
  - a steady hot-red **`■`** when it's **blocked** on you, and a calm teal
    **`■`** when it's **done**: a square is a settled state, and your turn.
    In mono (`C`, or [`NO_COLOR`](../config/colour-depth.md#no-colour-no_color)),
    which can't tell red from teal, a done is a **`◊`**. A
    done that landed while you weren't looking at its tab stays teal until
    you are, even after its report times out. When you come back to it, the
    status bar recaps what it did meanwhile until your next key: the turns
    it finished, the tools it called by name (a Claude tab), the files that
    changed in its worktree, and how long ago it finished,
    `2 turns · 14 tools (Edit 6, Bash 5) · 6 files changed · done 12m ago`.
    It never quotes the agent or says what a tool acted on;
  - a steady red **`✕`** when a program reports it **failed**; it pings as a
    block does and stays until you press **Enter** in the tab;
  - a blue hollow **`○`** when it's **waiting** on background work it started
    (a CI run, a build) that will wake it. `:why-status` shows what it said it
    waits on, and entering `waiting` pings nothing;
  - a quiet **`·`** when it's idle. A plain shell tab gets no dot until the
    program running in it reports one: a script can turn its tab red with
    `printf '\e]7501;state=blocked:kind=permission\e\\'`.

  The pulse animates only while something is working, so an idle spyc draws
  nothing. **`blocked` stays red** until you answer the pane by pressing
  **Enter** in it, or the agent reports again; a Codex question stays red until
  that question is answered.

  Where the state comes from, best first: the agent's own reports, through
  spyc's `report_status` tool and the status hooks spyc installs (claude and
  codex fully; agy partly, and its `done` needs agy ≥ 1.1.10); for a wait an
  agent can't report, such as agy's tool-permission prompt or a Codex approval
  dialogue, a verified prompt read off the screen; and failing both, output
  timing. The mechanics, per agent:
  [`docs/AGENT_ORCHESTRATION.md`](../AGENT_ORCHESTRATION.md).

  **It asks first**, once per agent: the first `claude`/`codex`/`agy` launch
  pops a `[Y/n]` ("show this agent's live status and give it spyc's tools?"),
  and the answer covers every project. `y` adds the hooks and the agent's
  `spyc` MCP entry to its own configuration, keeping your settings and key
  order; nothing is written into your projects, and nothing is removed at
  exit. Only `y` or `n` answers it; **any other key defers** and the next
  launch asks again, because the popup appears with the pane already focused
  and would otherwise swallow the start of what you typed to the agent. Codex
  reads its hooks at startup, so a codex already running picks them up on its
  next launch, and its own project trust and `/hooks` review still apply:
  spyc never approves hooks for you. **`:hooks`** lists each agent's answer,
  and **`:hooks on|off|ask <agent>`** changes it (the active tab's agent when
  none is named): `on` installs, `off` takes spyc's part back out, `ask`
  forgets the answer. If a claude live reload doesn't take, **`:hooks on!`**
  also restarts the active claude pane and resumes the conversation. Copies a
  version before 2.2 wrote into a project can be deleted by hand
  (`INSTALL.md`).

  **`:why-status`** opens the active tab's diagnosis in the pager: its state,
  where that came from (self-reported, program-reported, scrape-fallback,
  output-timing or, once its program has ended, process-exit), the seconds since its last output, and its hook setup. **`:activity dump`** has
  the same for every pane, with the last report each one received and its
  recent hook events. It keeps an event's name, tool and ids, never its
  arguments, prompts or responses, and treats them as what the agent claimed,
  not proof that a hook ran; `--status-trace` logs the same.
- **Agent notifications** (`[notify]` config) — the "which agent needs me" ping,
  fired the instant a pane transitions (0 delay, not a timer):
  - **Desktop notification** naming the tab (e.g. *"codex needs you — tab 2 is
    blocked"*) on `Blocked` and `Done`, and its project when several are open
    (*"codex in web needs you — web: tab 2 is blocked"*). A blocked agent's
    ping says what it waits on when its hook or the form on its screen names
    it (*"claude needs you: Bash"*, *"codex needs you: command"*;
    [`docs/config/notifications.md`](../config/notifications.md)).
    **On by default.** `desktop_via` picks
    how it's delivered — default **`"auto"`**: an **OSC-9 terminal escape over
    SSH** (so it pops on your *client* terminal, where your eyes are) and the OS
    notifier locally. Force it with `"system"` (OS notifier — the
    machine spyc runs on), `"osc9"` (terminal escape — needs iTerm2/kitty/WezTerm/
    …), or `"both"`. Set `desktop = false` to silence, or `desktop_done = false`
    to be pinged only when an agent is *blocked* (not on every finished turn).
  - **Terminal bell** (`bell = true`, off by default) — rings alongside the
    notification.
  - **Visual bell** (`visual = false` to opt out; **on by default**) — a brief
    spice-heat **border pulse** (spyc's pepper→ember→orange→spark gradient)
    sweeping around the whole frame; the branded, non-reflowing attention flash.
    When it rings for another project, a flash says where (*"web: tab 2 is
    blocked"*).
  - **Blocked-only by default for the intrusive channels.** `Blocked` ("needs
    me") fires every enabled channel; the routine `Done` (once per *finished
    turn*) fires only channels that opt in. The quiet desktop ping does
    (`desktop_done`, on) but the interrupting bell and on-screen flash stay
    `Blocked`-only so they don't ring/strobe every turn — flip `bell_done` /
    `visual_done` to fire those on `Done` too.
  - **`suppress_focused_tab`** (**off by default**) stays quiet when the
    transitioning tab is the one you're already watching. Off by default because
    spyc's keyboard focus doesn't mean your eyes are on the terminal — with the
    agent pane focused you're usually working in another app while it runs, so
    the "needs me" / "done" ping is exactly when you want it. Set it true to mute
    the on-screen tab.
  - **`:notify test`** fires every channel on demand (bell + visual + both desktop
    mechanisms), bypassing the config gating — to verify your setup without waiting
    for a real agent transition.
- **^a v** enter scrollback view — browse up to 10K lines of pane
  history in the **in-app pager**. Line numbers are off by
  default here (`l` toggles them, and
  `[pager] scrollback_line_numbers = true` opens with them). All pager
  keys work: `/` search with `n` / `N`, `:N` jump, `V` visual line,
  `^v` visual block, `y` yanks the selection, `l` toggles line
  numbers, `w` whitespace markers, `T` swaps between terminal
  capture and an agent's transcript, and (in an agent transcript)
  `t` toggles tool-call lines. The pty keeps running off-screen — output
  you miss while reading lands in scrollback for the next view. `Esc`
  snaps back to live — and so does scrolling *down past the end*, so a
  flick out the bottom returns you to the agent rather than parking you
  at `[EOF]`.
  - A full-screen program that isn't an agent (vim, htop, lazygit)
    keeps its history in its own memory, not the terminal's, so
    `^a v` can't show it: it flashes a hint pointing at the
    program's own history view.
  - **Agent transcripts.** Agents that keep an on-disk JSONL
    transcript — Claude Code, codex
    (`~/.codex/sessions/.../rollout-*.jsonl`), and Antigravity
    (`agy`, under `~/.gemini/antigravity-cli/`) — get the actual
    conversation instead of a screen capture: user turns, agent
    replies, and tool calls rendered in the pager, titled
    `(transcript)` rather than `(history)`. Replies render as
    Markdown, so a ` ```mermaid ` diagram in one opens as it does in a
    markdown file: `i` views it in the terminal, `o` in the OS image viewer.

    A codex transcript shows its messages, commands and tool calls, each
    once; its injected instructions and reasoning are left out.

    **When each message was written.** Agents show no times, so after
    a few hours it's hard to tell when the work happened; their
    transcripts record one per message, and the view shows it: a dim
    local time (`14:02`) in a column left of the text, beside a
    prompt's, reply's or shown tool call's first line of text (below a
    code block's rule, a table's border or a diagram's banner) wherever
    the minute changes, and a date line (`── Sat 2026-12-19 ──`) above
    the message wherever the day does. A message in the same minute as
    the last time shown has none, and so does a message whose record
    carries no time. Tool results show none. The time column is there to
    read, as line numbers are: the text wraps, searches and copies as it
    would with no times, and a yank (`V`, `^v`, `y`, `Y`) and `s` leave
    the date lines out too. With line numbers on (`l`), the times stay
    leftmost and the numbers sit between them and the text. `c` hides
    the time column and shows it again, and the choice holds for the
    scrollbacks you open after it, a reload's (`r`, `t`) included. The
    text keeps the width it has beside the times either way, so showing
    them again never re-wraps it.

    Tool calls are
    labelled with their salient argument — `⚙ Bash(Find foo call
    sites)`, `⚙ Edit(src/lib.rs)` — and each result shows a dim
    one-line output preview with a `(+N lines)` count. The
    transcript loads in the background, its newest lines first, so a big
    session doesn't stall spyc: older lines arrive above without moving
    what you read. A Claude Code session is read from its end, so its
    newest messages show at once however long it is, and the view goes back
    to the first one; past 100,000 lines the oldest are left out, and the top
    of the view says so. A message of more than 16 MiB leaves a line in its
    place that says how big it is, and a file that is cut short or written
    over while it loads leaves what was read, with a line at the top that says
    so. While older lines are still loading, the bottom row
    says so when you are at the top, a search that finds nothing says "so
    far", lines show no number, and `:N`, `y`, `Y`, `s` and `v`, which need
    the whole view, ask you to wait, as they do before the first line is
    there. `g` goes to the oldest line there is,
    then on to the first message once it is there, unless you move
    meanwhile. **`r`** reloads
    it, since the agent keeps appending while you read. If no transcript
    exists yet (brand-new session), spyc flashes a hint.
  - **The transcript wins whenever the terminal has nothing.** An
    agent with a transcript running on the alternate screen (e.g.
    Claude Code's full-screen mode) has no terminal capture at all,
    and neither does one whose pane hasn't scrolled anything off
    yet — same situation, so `^a v` engages the transcript in
    both, config gate bypassed.
  - **`T` swaps the source.** With both available, `T` flips the
    open scrollback between the terminal capture and the agent's
    transcript, and back; the choice sticks for that tab (so `r`
    reloads what you picked) and is dropped when the view closes.
    This is what inline Claude Code needs: both sources are real
    there, and only the capture holds what the shell printed
    before the agent started.
  - **Inline panes are config-gated.** When the agent runs inline
    (output scrolls into the main buffer) *and* a capture exists,
    the verbatim terminal capture works, so which one `^a v`
    opens first is a per-agent choice:
    `[pane] claude_transcript_scrollback` (off by default —
    inline claude captures fine from the terminal; a Claude tab's
    transcript comes from the `CLAUDE_CONFIG_DIR` that tab's
    claude runs with) and
    `[pane] agy_transcript_scrollback` (on by default). Codex
    transcripts are always on — there is no config gate.
  - **`t` toggles tool calls.** In a transcript scrollback, `t`
    shows / hides the agent's tool-use and tool-result lines (the
    `⚙`/`└` entries) so you can skim just the conversation prose,
    then bring the tool activity back. Shown by default; the choice
    persists across `^a v` re-opens for the session.
  - **`H` opens the scrollback's own help.** The transcript view has
    its own help (the keys above + a blurb on the transcript engine),
    shown in the bottom pane; pressing `H` again toggles to the full
    pager-keys help (separate but linked), and `Esc`/`q` returns to the
    scrollback. Like the scrollback, the help stays with its tab.
- **^a t** open the active `agy` tab's thinking history in the
  **in-app pager**, in the bottom pane: each turn's prompt (`❯ …`), then
  the reasoning agy recorded for it, oldest first, without its replies or
  tool calls. Prompts and reasoning carry the times `^a v`'s transcript
  shows, and date lines likewise. A long session shows its newest turns
  under a line saying older ones were left out. `r` reloads while the
  agent keeps running;
  `Esc` (or scrolling down past the end) returns to the live pane.
- **Ctrl+J** newline in pane (multi-line input for Claude CLI)
- **The kitty keyboard protocol** for a program that asks for it: Shift+Enter,
  Ctrl+I apart from Tab, Esc apart from Alt, Ctrl+Alt+letter and Super
  bindings reach it as the program expects. Only the program that asked gets
  them: a shell it leaves behind, or one you `^z` back to, gets ordinary keys.
  A program that asks for key releases and repeats gets those too, when your
  terminal speaks the protocol (Ghostty, kitty, WezTerm, foot, iTerm2). Just
  after a tab comes back from its jar, what you type waits until the jar says
  which program asked (a few seconds at most, while the jar is busy), then
  reaches it the right way.
- **gf** jump to a file path referenced in pane output; **gF** also
  opens the pager at the referenced line. The line is counted in the rows the pager
  shows, so on a page it lays out (Markdown, or JSON written on one line) it isn't
  the file's own line: `m` shows the file as it is written. Scans the last 200 lines of
  output (including scrollback) so paths in large diffs are still found.
  A path wrapped onto the next row — by the terminal, or by the agent's
  own line wrapping — is put back together. In a claude, codex, or agy pane
  the scan stops at its input box, and in a codex or agy pane at a live
  approval dialog too, so the draft and status line under it can't outrank
  what the agent printed. A relative path resolves
  against the pane's cwd, then its worktree root (a `cargo` run from `src/`
  prints paths relative to the root), then the focused column's directory
  and its worktree root, then PROJECT_HOME; the newest line that resolves
  under any of them wins. `J`'s default and `^a u`'s uppercase open use the
  same order. In a tab on another host they read [the host's
  file](#files-on-a-host).

A codex tab keeps the `CODEX_HOME` it launched with (default `$HOME/.codex`,
after your shell rc and any `:setenv`) through restart, save and restore, and
fork, and finds its transcript there; how spyc tells two codex launches apart is
in [`docs/HARNESS.md`](../HARNESS.md).

### Multi-tab

Multiple tabs, each running an independent pty:

- **^a c** new tab: asks for the command and opens it in the default cwd
  (below), the project home unless you've changed it. **^a C** asks for the
  command and then the working directory, offering the focused column's
  worktree root, for a tab that should run somewhere else. `%` in the
  command expands to the selection as it does for `!`, each path named from
  the tab's working directory, so `tail -f %` follows the highlighted file;
  `%%` is a literal `%`. A command may open with variable assignments, as
  at a shell prompt: `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE=1 claude` is still a
  Claude tab.
- **^a K / ^a x** close the active tab — confirms first (`y`/`N`) when the
  tab's child is still running, so a stray keystroke can't kill a live agent
  session; an already-exited tab closes silently. An `[exited ?]` tab's
  program closed its terminal and may still run, so closing it asks too,
  naming the program, as `Space x`, `:q` and `:pane-to-task` do; a key typed
  before that question shows doesn't answer it. `:detach project` and
  `:upgrade`, and in a spyc not yet in a jar of its own `^d`, would end it
  too, so they refuse until you close the tab. On macOS a tab whose program closed its
  terminal still counts as running, and asks as one, if that program or the
  shell that started it opened `/dev/tty`, as bash does when it starts. Closing a tab
  ends its program, one that let go of its terminal and runs on included:
  without a
  jar that one is hung up on, and killed if it still runs two seconds later.
  If spyc itself ends within those two seconds, a program that ignores the
  hangup runs on
- **^a 1..9** switch to tab N
- **^a P** pipe selected file contents to the pane. Content over 8 MiB asks
  for confirmation of its size (`y`/`Y` sends, other keys cancel). A confirmed
  one is refused while other input is still queued for the pane; otherwise it
  goes as one paste, and the pane takes no other input until it's written. An
  ordinary paste over 8 MiB is refused. A tab whose program runs in a jar
  takes at most 16 MiB at once, what its jar holds unread: a larger pipe is
  refused and none of it sent.
- **^a p / ^a [** prev tab
- **^a n / ^a ]** next tab
- **^a ^a** jump to the last-active tab (screen/tmux "last window")
- **^a r** rename the active tab
- **^a R** restart the active tab — respawns the same command in the same
  working directory, **in place**, so the tab keeps its number (and its `^a r`
  rename). Confirms first (`y`/`N`) when the child is still running, for the
  same reason `^a x` does; an already-exited tab restarts silently. Once an
  exited tab has started again, the flash names what its last program left
  running, each by its pid and command (a server put in the background, say),
  and leaves it running. It names only what spyc can tie to that program, by
  the variable that names the tab's jar in its environment. So a program whose
  environment spyc can't read isn't named: macOS hides that of its own programs
  (`sh`, `sleep`), and Linux that of another user's and of one that guards its
  memory. Nor is one that changed that variable or went into a session of its
  own, as a daemon does, and nothing is named if the last program ended before
  spyc could tell which process it was. An
  agent's tab comes back in its conversation, the one a session save records
  for it and `spyc -r` would resume, so `^a R` is also how a running agent
  picks up an update: claude is handed it with `/resume`, and codex, agy and
  zot by their own resume. A conversation an earlier tab runs is never taken.
  The tab keeps its scope claims while it resumes. A tab with no
  conversation yet starts fresh and says so, as does a codex or zot tab whose
  conversation spyc never learned, since the last one in the directory may be
  another tab's: `/resume` in codex or `/sessions` in zot goes back to one. A
  shell running an agent restarts as its shell. Scrollback starts fresh
- **^a F** fork the active tab — its conversation carries on in a new tab as a
  branch, and the original stays where it was. claude branches with
  `--resume <id> --fork-session` and codex with `codex fork <id>`: a new
  session that starts from the old one's history, which the agent replays on
  screen and `^a v` reads back. Each needs a conversation on disk first, so a
  tab that hasn't had a prompt has nothing to fork yet. agy and zot can resume
  a conversation but not branch it, so `^a F` says so rather than opening one
  conversation in two tabs. A codex command spyc can't rewrite exactly is
  refused rather than forked with different settings. A tab running anything else forks
  into a copy of its command, opened at the tab's current directory. `docs/HARNESS.md` §4
  has the per-agent detail
- **`:pane-info`**, or the **info** row of the tab's menu (`^a .`), shows what
  the active tab runs, in the pager: its label and id, its project and agent;
  the command spyc started, its pid and how long ago; its jar's socket and
  pid when it runs in one; and the process in front of its terminal now, with
  its pid, whole command line and working directory. A shell tab running
  `vim` shows the shell as started and `vim` in front. What spyc knows shows
  at once, and the rest fills in when it has been read; a jar that doesn't
  answer leaves it `unknown` and says why. An agent asks the same with the
  `get_pane_info` MCP tool ([agents](agents.md))
- Activity indicator (**+**) on background tabs that have new output
- **Startup tabs**: `[pane] tabs = ["claude", "zsh"]` (or `[[pane.tab]]`
  tables with a per-tab `cwd`, `label`, and `agent` for a command that wraps
  one, like `npx @openai/codex`, which then runs as written but is that
  agent's tab) opens those tabs at launch, the
  config-driven version of pressing `^a c` once per tab. A tab whose `cwd`
  isn't a directory opens in the default one, and the message at launch
  names it; a long path is cut at its front, so its last folders show. `spyc -r` restores
  its saved tabs instead. Yours in `~/.spycrc.toml`, or in a project's own
  file under `~/.config/spyc/projects/`, open unasked. A
  project-local `.spycrc.toml` list runs only after you approve it in a
  pop-up (`y` run, `n` never, `Esc` not now); any other key or a click
  pulses the screen's border. The approval binds to the
  exact commands and cwds, so an edited list asks again. `:startup-tabs`
  shows the answer, and `:startup-tabs forget` clears it. Reference:
  [Startup tabs](../../CONFIGURATION.md#startup-tabs--pane-tabs)
- When the tabs overflow the divider, labels crop so every tab stays visible
  and clickable. Labels that start alike crop to what tells them apart:
  `watercooler-cloud` beside `watercooler-dashboard` shows as `…cloud`, or as
  `water…cloud` when there is room
- **Default command** for `^a c` resolves in this order:
  `$SPYC_PANE_CMD` env var → `[pane] default_command` in
  `.spycrc.toml` → built-in `"claude"` fallback. Switch your daily
  driver to codex (or anything else) by adding
  `[pane]\ndefault_command = "codex"` to your config.
- **Default cwd** for a new pane (`^a c` and bare-spawn / `F9 resume`)
  follows `[pane] new_tab_cwd`: `"project_home"` (default) pins it to
  `PROJECT_HOME`, wherever the columns are browsing, or to the project's
  start dir when it has no home; `"worktree_root"` anchors it to the
  focused column's worktree/repo root — `gw`'s target, and the column
  `^a k` returns to, so a pane opened while browsing a linked worktree
  lands there; `"browse_dir"` opens it in the focused column's current
  dir. Inside an archive, where no program can start, `"worktree_root"`
  and `"browse_dir"` open it in the directory holding the archive instead.

A tab's command line isn't private. spyc saves each tab's command, with its
arguments, so it can start the tab again after a crash, a `^d` or `spyc -r`.
While the program runs, your system also shows its arguments to other users of
the machine, in `ps` and tools like it. Put a token or password in the
environment or in a file the program reads, not on its command line.

### Tabs in jars

Each tab's program runs in a `spyc-jar`: a small process that holds its
terminal, so the program outlives spyc. After a crash, a panic of spyc's
or a closed terminal window included, `spyc -r` takes each tab's program
back, still running, with what it printed meanwhile; a `!` capture that was running is offered back with
the jars no spyc owns. A closed window or a dropped SSH link ends spyc
quietly, with no crash report.

A tab whose jar can't start says why and ends `[not started]`. What `^a R`
does then depends on the program the tab had before:

- **It had none, or spyc saw it end:** `^a R` starts the tab.
- **It may still run**, as one restored from a tab without a jar can: `^a R`
  looks for it first. It starts nothing beside it and gives the `kill` that
  ends it, in a later session too, and it starts the tab once the program has
  ended.
- **Nothing names it:** `^a R` never starts the tab, even if the program has
  ended, and the tab's screen says it can't be restarted. That is a tab
  restored from a save that names no program (unless spyc noted that the
  start had begun nothing, as while a slow `spyc-jar` kept it waiting: then
  `spyc -r` starts the tab, and after an `:upgrade` `^a R` does), or one whose jar, not the one its
  session recorded, still ran as `spyc -r` began and had gone before spyc could
  take it back. The way out is `^a x`, which closes the tab, then `^a c` with
  the same command.

A live tab whose program `^a R` has ended, and whose new jar then can't start,
says why too, and `^a R` starts it again. So does a tab whose jar ended before
spyc asked it for its program or for want of a thread, one whose directory isn't
there when its program is started, and one whose start spyc couldn't note in its
state folder, as on a full disk: it isn't started until that can be written.

You can quit while tabs are still coming back or starting: the quit ends
their programs, and the next `spyc -r` starts each tab again. A tab or a task
that is still starting can't be moved by `:pane-to-task` or `:task-to-pane`:
spyc says so, and the move works once its program runs.

A jar that was asked for its program and was then
killed before it answered leaves a tab that can't be restarted, which `^a x` closes. So does a tab whose jar
ended its lease and has gone by the time spyc takes it back: it reads
`[jar lost]`, and nothing names its program any more. A tab whose jars'
directory has too long a path for a socket says so, naming the directory
and the variable that sets it, and starts nothing. Sometimes spyc
can't find or reach a tab's jar and nothing shows that it ended: the session
didn't record which process the jar was, and a logout has removed its socket
and lock file. The program may still run there, so `spyc -r` goes by what
the session recorded of it. If the program or anything it started still
runs, the tab is left `[detached]` and nothing starts. If all of it has
ended, the tab starts it again. If the session didn't record the program, or
was saved while the tab was starting, nothing starts and the tab reads
`[jar unreachable]`. So does an open tab that finds no such jar when it
takes its program back. `^a R` on a tab left either way starts nothing
while its jar can't be found, and says so.
A program slow to start (macOS checking a new binary before its
first run, a loaded machine) is waited for as long as its jar runs: after
10 s the tab says it hasn't started yet, and it opens once it has. A
program that ignores the hangup can outlive its jar: `^a R` on that
`[jar lost]` tab then starts nothing and says so in one line: first the
`kill` that ends what still runs, listing every pid, then up to three of
them with their commands and "and N more" for the rest, for you to end or
keep (closing the tab keeps them); once they have ended, `^a R` starts the
tab. It names them only while the program itself still runs: once the
program has gone, what runs under its process group may be a later
process's that took its pid, so `^a R` refuses beside it and names no pid. A restart whose jar is lost while it waits to end the program starts
nothing either and gives the same `kill`; there too `^a R` starts the tab
once what still runs has ended. Nothing says a tab started or
restarted until its program has. `spyc -r` leaves such a tab `[detached]`
with a note saying its program outlived its jar, or, once the program has
gone, that what runs under its process group can't be tied to it, without
saying it ran on; written once, it names no pid, since that pid may be
another process's by the time it's read. `^a R` on that tab looks again, so
while the program runs it refuses, giving its pid and the `kill` that ends
it, and it starts the tab once nothing of the program runs, in a later
session too. A tab restored from a save that names no
program spyc can look for, as one taken while the tab was starting, can't be
restarted: `^a x` closes it, and `^a c` opens a new one. A
command is shown as the process gives it, so wherever spyc names a
process, a tab or a program it didn't name itself, a control or invisible
character in it (a bidi override, a zero-width space) is shown escaped,
`\u{202e}`, and a long one is cut with a count of what's hidden, a path
at its front so its end shows. A jar left with no spyc past its
`--linger-ownerless-ms` (spyc itself never sets one) ends its program as
closing its terminal would, but if the program still runs two seconds after
the hangup, the jar kills its whole process group, so a job that ignores the
hangup in that group ends with it. When no
`spyc-jar`
beside spyc is usable, spyc says to check its installation and offers, once
a session, to run tabs without jars. When spyc's own copy of `spyc-jar` can't
run at all, jars start from the one
beside spyc for the session, and spyc says so once. One that is only slow to start, as a new
binary can be on macOS or a busy machine, is waited for: tabs and `!` commands start once it
does, and after a minute spyc says they wait for it. `[pane] jars = false` runs every tab
without one. Running without jars is deprecated in 3.0 and goes in 3.1, and
spyc says so when your config turns jars off and when it offers. A tab sent
to the background as a task (`:pane-to-task`) keeps its jar. A spyc that starts and finds jars no spyc owns, left by a crash
that no `spyc -r` took back, names them in a pop-up (jars another spyc is
taking over, as `:detach` or `^d` hands them on, are never among them, nor
are those of a session `spyc -r` asks whether to take over, nor those of a session
a spyc took over with `t`, while it checks them, after you drop that take-over
with `Esc`, or in the spyc that was refused it, nor those of a session this
spyc has only a copy of, nor one `spyc -r`
left alone because it didn't answer and said it kept for a later restore,
which stays that restore's once it answers, in this spyc and in any spyc
started while it runs, nor any of a session from the moment a `spyc -r` picks
it): `r` takes them back as
tabs and tasks, still running, `d` asks whether to end them, which only
`Y` (shift-y) does, and `Esc` leaves them running. A jar that a saved session
lists is named with that session. A jar whose program has
ended since is named as ended: `r` brings it back as a tab showing what the
program last showed and how it exited (`[exited N]`), where `^a R` starts it
again (an ended `!` capture or task comes back as a background task, with its
output and how it exited), and `d` asks to end only the programs still
running, naming the ended ones apart (it asks each jar again first, so a
program that ended while the pop-up was up counts as ended, and a jar another
spyc has taken is left out); when none still runs, `d` asks whether
to discard their jars, which again only `Y` does. `Y` checks again before it
ends anything: a jar another running spyc has saved in its session since the
pop-up came up, as a `spyc -r` pick does when it keeps a jar for a later
restore, or whose session a `spyc -r` is restoring now, is left running, and spyc names the spyc that holds it. A `spyc -r` pick of
a session whose jars were ended this way while its picker was open names
each program as ended, not by this spyc, as the pop-up named it, and starts
its tab again. A tab whose jar `spyc -r` kept for a later restore
stays in the session, unopened (session info, `Space s`, names it and why), so `^d`
and `:upgrade` hand it on with the rest, and the spyc that takes the session
takes the jar back as that tab. A jar that
another running spyc has saved in its session is offered only once spyc has
asked that spyc and it says it doesn't hold the jar, as when the spyc that
took the jar from that session has ended. One that spyc says it holds, or
that it doesn't answer for (suspended, or held in a debugger), isn't offered:
spyc names it as held by that spyc, by its pid, adds "not answering" when that spyc
didn't answer, and leaves it to that spyc. One that
spyc is still starting, or hasn't saved yet, is left out of the offer. Keys spyc had read
before it drew the pop-up don't answer it, and no word typed by accident
ends a program: that takes a lowercase `d`, then a capital `Y`. A letter
typed with `Ctrl` or `Alt` held answers no pop-up of this kind, so `^d`
here does nothing.

A tab's program never runs twice. A tab whose jar still runs is taken back for as long as that
jar runs: a jar that's busy or stopped is waited for, and the tab's screen says so. A `!` capture
or a background task whose jar let spyc go (spyc stopped past its jars' deadline) is taken back
the same way, still running, and what it prints after shows where it left off. What you type or
paste while a tab is taken back reaches its program once the tab is back; `^d` or `:upgrade` before
then asks first, as it would be lost. If spyc was let go just as
it sent some, and can't tell whether the program read it, it doesn't send it twice, and says how much may be missing. A session restored
in the moment after its quit, or a project reopened just after it was closed, its jars still
ending, starts again each tab whose program the quit's or the close's signal ended, once its jar has gone, an agent in its conversation. `^a R` while the tab
waits changes nothing: the tab starts as soon as that jar has gone, once, even after a crash of spyc meanwhile. spyc also starts again each tab whose
program was killed or terminated after spyc itself stopped, as in a crash. A tab restored just as
another spyc ends its jar (`d`, then `Y`, at the pop-up) says that its program has ended, waits for
that jar to go, then starts again. A program that handles
that signal and exits by itself comes back as a tab showing its end (`[exited 143]`, say), where
`^a R` starts it again. When one spyc hands its tabs to another (`^d`, `:upgrade`, `:detach`,
`:attach`), a tab whose program has ended, however it did, is started only by `^a R`. A tab left
`[detached]` says why on its screen: another spyc owns its jar (naming its pid), this spyc has no
token for it, nothing can tell whether its jar still runs, its jar runs but can't be reached, or
this spyc runs tabs without jars. A jar can't be reached when its socket went with the runtime
directory, as a logout and a login within a minute leave it; it puts the socket back within a
minute, and `^a R` on that tab then takes it back, its program untouched. If that jar ends first,
the tab reads `[jar lost]` by itself.
`^a R` on a tab whose jar still runs asks first, then ends the program in its jar and waits for
the jar to go before it starts the tab again, with or without jars. Once the tab has seen its
program exit (`[exited N]`), `^a R` and `:hooks on!` start it again at once, asking nothing, though
its jar takes a moment longer to go. A restart that ended the program and then couldn't start it
again, even with no thread left to the user, leaves the tab saying why, and the next `^a R` or
`spyc -r` starts it, an agent in its conversation. A live tab whose jar has lost
its socket and lock file is ended the same way, over the tab's own connection to the jar. `^a R` refuses, and says why,
where another spyc owns the jar (asked at that moment, naming its pid), where this spyc has no
token for it, where its jar doesn't answer (stopped, say), and where nothing can tell whether it
runs; a restart that refuses sends the program nothing. Once the program has been told to end,
the tab says it waits for the program to end, then for its jar to go, for as long as that takes:
`^a x` closes the tab and starts nothing, saying the program was told to end in its jar, which it
names, and that its end wasn't seen. If the jar's connection closes before the program's end
is seen, nothing starts and the tab says so; once that jar has gone, the tab reads `[jar lost]`,
and it, `^a R` and `:hooks on!` give the `kill` that ends what still runs of the program. The tab
can't be restarted after that either, since another spyc may have started its program again
meanwhile: `^a x` closes it. The same goes for a restart refused because the jar didn't
answer, when that jar then dies.
Nothing `^a R` asks or `:hooks on!` says of such a tab says its program still runs, nor what a second `^a R` shows, whatever refuses it. If the jar dies once the kill has gone, taking its socket and lock file with it, the restart starts nothing while anything the program left outlives the jar, naming it. So it is when the jar dies before anything was sent, or has gone by the time you answer `^a R`'s question: nothing starts in the place of a program whose end wasn't seen while anything it left still runs. With `[pane] jars = false`, `spyc -r`
leaves a tab whose jar still runs `[detached]` rather than start it a second time. When a cleaner
of `$TMPDIR` has removed a running jar's socket file, the jar puts it back within a minute: `^a R`
waits for it, saying so on the tab's screen, and gives up after a little over a minute without
starting anything. A jar that still runs with neither its socket nor its lock file (a jar ending
removes both just before it goes) is waited on the same way, for a restart's usual while; one that
outlasts it can't be reached, and `^a R` starts nothing; the tab says `^a R` starts it again once
its jar can be reached. So does a second `^a R` made while the first waits on such a jar.

A start names only the program it started: once its jar welcomes spyc, or spyc's own PTY has run
it. A start that failed after that point told that program to end: `^a R` starts the tab again
once it has ended. While it still runs, `^a R` ends it in its jar if that still stands; else it
starts nothing and gives the `kill` that ends it. One left `[detached]` at the jar it asked for,
and one spyc ended with before the jar welcomed it, leave a tab that names no program. `^a R` and
`:hooks on!` refuse on such a tab, naming the jar it asked for; `^a x` closes it.

A live tab whose jar answers nothing for a few seconds (stopped, or starved) reads
`[not answering]` until the jar speaks again; nothing is ended, and once the jar answers the tab
is live again with nothing typed.

A tab whose jar sends a message this spyc doesn't know, as a jar of a newer spyc can, lets go
of that jar and reads `[detached]`, its screen saying:

```text
[spyc: this tab's jar sent a message this spyc doesn't know (kind N), so the tab let go of it. Its program runs on in the jar. A newer spyc can take it back: :upgrade. ^a R ends the program and starts it again; ^a x closes the tab and leaves the program running.]
```

The program runs on untouched, and spyc doesn't try that jar again by itself. `:upgrade` to a
newer spyc takes the tab back, still running. `^a R` asks first, then ends the program in its jar
and starts it again; if the jar sends such a message again while `^a R` ends the program, `^a R`
stops, says so with the kind, and starts nothing. `^a x` closes the tab and leaves the program
running. A tab that `spyc -r` takes back from such a jar is left the same way.

An agent in a jarred tab keeps spyc's tools when its spyc goes: after `spyc -r` takes the tab
back, its next tool call reaches the new spyc, and a call made while no spyc has it waits for
one, then fails without ending the agent's connection.

A session saved by this version isn't one spyc 2.4.0 or older restores: going back to 2.4.0
never starts a program a second time beside the jar that still runs it. `spyc -r` in this
version still restores a session an older one saved, and says when 2.x can no longer restore it
(`saved by spyc 2.x: 2.x can no longer restore it`). A tab restored from a session an older spyc
saved, 2.x's included, isn't checked for anything of its program that still runs: it starts as it
did then.

A spyc started after you install a new one moves each tab's jar to the new build in place: the
same program, still running. It takes one tab at a time, each between an agent's turns, and the
tab's output pauses for a few seconds while its jar switches over. A jar that can't switch says
why, and the rest stay on the build they run.

`spyc --jars` lists your jars: each tab's label, whether it's a pane, a task or a `!` capture, its
agent and project, its program's pid, its jar's pid, the build its jar runs, and whether a spyc
owns it, with that spyc's pid. One with no label is named by its command, else by the
directory its program started in. A jar that failed keeps a record of why beside its socket
(`<socket>.log`), as does a jar whose program has ended, until spyc collects the exit: it says
how the program ended, its exit code or the signal that ended it. `spyc --jars` names the
record, a tab whose jar failed says where it is, a tab whose jar went after its program ended
says how the program ended, and `:stderr` gives the jar's exit. A tab whose jar couldn't learn
how its program ended reads `[exit unknown]` and shows what the record says. A gone jar's record stays until a tab's note or `spyc --jars` has shown
it to you, all of it; spyc's next sweep of gone jars then takes it. A line in `:stderr` doesn't
count, and neither does a showing the record has outgrown. When a tab whose last jar left a
record starts a new one (`^a R`, or `spyc -r` starting it afresh), the old record is set aside as
`<socket>.<n>.log`, and the tab says where: that the last jar failed when the record says so,
how its program ended when the record says that instead. `spyc --jars` lists it the same way
until you've seen it. A record also notes what happened as its jar ran on, such as an upgrade the
jar refused: a tab may show a note, but never as why its jar failed or ended.

spyc trusts a jar only in a directory that is yours alone, closed to everyone else. Where
another user made the directory first or can write in it, as can happen on Linux with neither
`XDG_RUNTIME_DIR` nor `TMPDIR` set (`/tmp/spyc-<uid>`), `spyc attach`, `spyc shutdown`,
`spyc --jars` and a new tab refuse it and say why, and no tab starts in a jar until the
directory is yours again.

A spyc can also run in a jar of its own, so it outlives the terminal it was started in.
`spyc attach NAME` attaches your terminal to such a session by its name (the one spyc shows,
such as `CORIANDER_CLOVE`). With no name it attaches to the one no other terminal has, or lists them
and asks which. With none running it says so, and names `spyc -r` when a saved session's programs
still run in their jars, as after you quit the terminal a spyc not in a jar of its own ran in.
A session attached or open in another terminal stays there; `spyc attach -d` moves it to yours, and
that terminal is left as it was before spyc. One whose terminal has gone needs no `-d`. `^d` detaches (see [Projects and sessions](projects.md)).

A terminal stays attached while the computer sleeps. If the session drops it because `spyc
attach` couldn't run for a while, as can happen when the computer briefly wakes in the
background, it attaches again by itself once it runs, and spyc redraws. When the session is there
but doesn't answer it then, as on a computer just woken, `spyc attach` waits for it, and says so
after 20 s. Keys typed meanwhile are dropped. A session that stops answering a terminal it hasn't
dropped leaves the screen still, with no word of it, until it goes on. `^\` ends either wait.
`^d`, `^\`, and the session ending still end the attach.

`^\` ends `spyc attach` only when it arrives alone, as a key press does, or last of what you typed
as it connected: a paste that holds the byte reaches the program whole. If you leave while a very large paste (tens of MB) is
still waiting to be sent, because the program isn't reading, the last line says how much was
left. It says nothing of what was sent and not yet read. A terminal with the kitty keyboard
protocol (Ghostty, kitty) sends spyc its own `^\`, which toggles the pane as it does anywhere.
On a terminal without it (Terminal.app, for one) `^\` in an attached session detaches; `F10`
toggles the pane there.

### Remote hosts

A remote host is a machine whose programs a tab can run, reached over ssh. Name it in
`~/.spycrc.toml`, its name first and its ssh alias second:

```toml
[remote.hosts]
buildbox = "buildbox"
```

`:remote connect buildbox` connects and readies it. spyc keeps one ssh connection to the
host while it runs, and ends it when it quits, when its window closes or when a plain `kill`
ends it. After a `kill -9` the connection stays until the next spyc on this machine connects
to a host, or the link drops. spyc asks the host what system it runs, and puts its own
`spyc-jar` and `spyc` for that system in spyc's state directory there
(`~/.local/state/spyc/jar-bin`), unless this build is there already. The status line, and
`:events` after it, says how it went:

- `remote buildbox: ready, linux-x86_64, this build put in <directory>`, or `already in`;
- `can't connect` and ssh's own words: the host, or a jump host on the way to it, is
  unreachable, or wants a password, a passphrase or its host key accepted. spyc never asks
  for one: use a key without one, or an agent, and run `ssh buildbox` once yourself to
  accept each host key. When ssh gives no reason, a jump host's banner may stand in its
  place;
- `can't connect: no answer within 60 s`, then what ssh last said, if anything: a login that
  waits for a check in a browser names its address there. Run `ssh buildbox` once yourself to
  pass the check, then connect again;
- `the connection was lost while …`: try again;
- `it runs <system>, and spyc has no build for it`, or `this spyc carries no build for …`:
  spyc ships for Linux on x86_64 and ARM64 and for macOS on Apple silicon, and a build that
  doesn't carry the host's system starts nothing there;
- `restart spyc, then connect again`: spyc was upgraded, or its file moved, while it ran.
  Nothing is sent until you do;
- `can't write spyc's store` or `can't run there`: spyc's state directory on the host is
  read-only or on a full disk, or mounted `noexec`;
- `the far side's "…" holds …, which spyc won't put in a command`, or `… holds a line
  break`: the host's `HOME`, `XDG_STATE_HOME` or `XDG_RUNTIME_DIR` holds a space, a quote or
  another character a shell reads, a control character or one that isn't seen. Letters of any
  language are fine;
- `spyc won't use its store there: … is a link` or `… is not yours`: spyc's state
  directory on the host, its `jar-bin` or the entry in it is a link or belongs to another
  user. spyc runs and writes nothing there until you remove it.

spyc runs nothing from the host's store that isn't this build's own two files, and its user's
alone: a file there that another build left, that is a link, or that someone else could
have written is replaced with this build's, and a directory of spyc's that others could
write is made yours alone first.

spyc reads no ssh configuration or key itself: the alias goes to `ssh` as written, so
`~/.ssh/config` decides the user, port and jump hosts. A `RequestTTY` or `RemoteCommand`
there is for your own logins: spyc's commands take no terminal and run as spyc gives them.
So are its port forwards (`LocalForward`, `RemoteForward`, `DynamicForward`): spyc's
connection takes none of them, so it connects while your own session holds them, and leaves
them free when it doesn't. It never forwards your SSH agent or X11, even when
`~/.ssh/config` says `ForwardAgent yes` or `ForwardX11 yes` for the host. Only your own
config files may name a host; a repository's `.spycrc.toml` that does is ignored with a
warning.

### Tabs on a remote host

`:tab @buildbox claude` opens a tab whose program runs on buildbox, in your home directory
there; `:tab @buildbox` runs your own shell there. It connects first when it has to. A
startup tab does the same with `host` ([details](../config/remote.md)). The divider shows
`buildbox:~`, the host before the directory the program started in.

The program runs in a `spyc-jar` on the host, as a local tab's does here, so it outlives
the connection and spyc. It gets the host's own environment, and none of this machine's but
the terminal's type.

- **`^a x`** ends the program there, and asks first while it may still run there, whatever
  the tab shows. So do `Space x` and `:q`. **`^a R`** ends it and starts it on the host again,
  and starts one that has ended, though it names nothing the last program left running there.
  **`^a F`** opens another tab on the host with the same
  command, unless that command gives an agent a prompt, which the copy would be sent again.
- **`^d`**, `:upgrade`, `:detach project` and `:detach tab` leave it running, and the session
  that has it next takes it back, a tab still waiting for its host included. They ask first,
  or are refused, for a key that is still on its way to the host or that a dropped link kept
  from it. `:detach` says so once for a key that is lost already, and goes ahead when you type
  it again. spyc can't see there whether a program has read what the `spyc-jar` was given, so it
  says nothing of that.
- **`:q`** ends it, and `spyc -r` starts the tab on its host again. Where a host can't be
  reached, the quit says that the host was unavailable and likely still has running jars, and
  for which tabs; `spyc -r` takes such a program back rather than start another. While a tab
  waits for its host, `:q` and `Space x` say that much as they ask: a yes ends the program only if its
  host can be reached again. While a link stands still the quit waits, and says for what, and that
`^c` leaves the other hosts be. Press it at any time: spyc then says of them that they were
  unavailable; what runs here is ended all the same.
- **A link that drops or stands still**, as when the laptop slept, the VPN went or the wifi
  changed, brings the tab back by itself once the host answers, its program the same one and
  its screen whole. Meanwhile the tab says that the link dropped, and its label says `[host away]`.
  `ssh` can take 45 seconds to see that a link has gone. spyc then tries the host again,
  at first after a second and later every 30 seconds, once for all the tabs there.
  What you type meanwhile is kept and sent once. What was on its way as the link stopped may
  be lost, and the status line says how many bytes; none of them is sent again. `^a R`
  meanwhile asks, as it does of a live tab, then ends the program and starts it again
  once the host answers.
- **A host that would ask for something**, a password, a key's passphrase or whether you trust
  its key, isn't tried again by itself, and spyc never asks for it. The tab says so. Log in to
  the host with `ssh` in a terminal, or unlock your key, then press `^a R` on the tab: it tries
  again, and ends nothing.
- **A program that ended or was taken while the link was gone** isn't started again or taken
  back. When it ended, the tab shows that, and `^a R` starts it. When another spyc or
  `spyc attach` has it, it is left to them, and the tab says that.
- **A host that can't be reached** as a tab is restored or restarted: the tab says so and
  tries again, for as long as it is open, and nothing is started in its place. A new tab says
  why and stays `[not started]`.
- **A start whose answer is lost** with the link may have gone through, so the tab says its
  program may be running there and asks the host. It takes that program once the host says it
  runs, and starts another only once the host says it never ran or has gone.
- **A host that can't say what became of the program** starts nothing. The tab ends
  `[jar unreachable]` and says why: the host has no record of the program, as when its name
  reaches another machine or its files are gone; it is another machine that shares the first
  one's home directory; or the `spyc-jar` there was killed and the program runs on without
  it. `^a R` then asks before it starts another copy, which may run beside the first. While
  you don't, `spyc -r` looks again each time, and takes the program back if the host has it
  after all. A question from `^a R` or `^a x` that still stands as the tab comes to this goes,
  as it was asked of a program on its way back: press the key again. A host that has only restarted starts the tab again as `spyc -r` does any other.
- **An agent given a prompt** on its command line gets it once, as it does here
  ([details](projects.md)): a tab whose program has gone comes back unstarted, and `^a R`
  starts it, sending any prompt again. This holds for codex too.

Nothing of a remote tab ever runs on this machine, whatever state it is in. A remote tab
can't become a background task.

A 3.0 spyc that opens the session leaves the tab unstarted and says where its program may
run. If it then saves the session, the tab's host is lost, and `^a R` there or in a later
spyc starts the command on this machine.

### Files on a host

The paths a remote tab prints are its host's, and the keys that act on a path act on the file
there:

- **`gf`**, **`gF`** and a path picked with **`^a u`** read the file from the host and show it
  in the pager as `buildbox:/srv/app/src/a.rs`, at the line printed with it. A relative path
  starts from the folder the tab's program is in, and from no other: when that can't be told, as
  once the program has ended, only a path from `/` or `~/` can be read. `gf` and `gF` do the same
  here, as the list can't show a folder on a host, and take the newest path that is a file, so
  the folder in a shell's prompt doesn't get in the way. When a newer file there can't be read by
  your user, they open the older one and say which they passed by. They say so too when they pass by a newer
  relative path whose folder can't be told.
- **`J`** offers the tab's newest path as `buildbox:/srv/app/src/a.rs:12`. You can type one too,
  for any host in `[remote.hosts]` that spyc is connected to: `buildbox:/etc/hosts`,
  `buildbox:~/notes.md`, or `buildbox:src/a.rs` from the active tab's folder (from your home
  there when the tab isn't on that host). A path with no host is this machine's.
- **With a [`map`](../config/remote.md#files-you-open-from-a-host-map)** that names a file here
  which is there, that file opens instead, as at a local tab, so you can edit it. Without one,
  spyc never opens a file here that only has the same path.
- **The file is only read.** `v` and `p` in the pager are refused, and `s` saves the text it
  shows here (a binary file's hex dump, and only the first part of a long one).
  spyc doesn't write to the host, and doesn't notice when the file changes: open it again.

The prompt row says what it waits for and on which host, and `Esc` gives up, while the file
comes or while spyc lays it out. After 30 seconds without the whole file spyc stops by itself. It reads the first 5 MB of a file, and the title says so when there is
more. A link is followed. A folder, a device, a pipe, a socket or a link that leads nowhere is
named as that and not opened, and so is a path that isn't there. If a start-up file of your
login shell there (`.zshenv`, `.bashrc`) reads all of its input, it takes what spyc asks too:
spyc then says so and opens nothing. A path with characters that
don't show isn't asked for. While the tab has no link to its host these keys say so, and work
again once it is back.

Other keys at a remote tab:

- **`^a s`** types the host's path for what you selected in the list, by the `map`. A file the
  map doesn't cover has no path there, so it is refused. A prompt template (`:prompt`) does the
  same.
- **`^a F`** opens another tab on the same host, in the folder the first was started in.
- **`!`** runs in the list's folder on this machine, and the previews and `e` are of the list's
  files, whichever tab is active. To run something on the host, use a tab there.

### spyc's tools for an agent on a host

An agent in a remote tab can use a part of spyc's tools. It needs spyc's entry in its own
settings on the host, as an agent here does: spyc doesn't put it there yet, so run
`spyc --install-agents` there once, with a spyc installed on that host. Then:

- **It reports its turn**, and its tab's dot follows, as a local agent's does.
- **It claims files** for its own tab, lists and releases its own claims and waits for others'.
  Of another tab's claim it learns only the paths your `map` gives. A claim with a wildcard
  needs the whole path on the host (`/srv/app/src/*`).
- **It reads and searches files here**, and asks git, only in the directories the host's
  [`map`](../config/remote.md#files-an-agent-there-may-read-map) names. With no `map` it is
  refused.

Every other tool is refused: it can't write, move, run or delete anything here, steer spyc,
type into a tab, or name another tab. What runs as your user on a host can use the socket of
any of your tabs there, so all the agents on one host are trusted alike: one that means harm
could report or claim for another of that host's tabs, though never for a tab on another host
or here.

It reaches spyc through the ssh connection, by a socket on the host that only your user there
can open. The socket goes when the tab closes or spyc ends. When the link drops, the tab that
comes back has a new one, and the agent finds it by itself. A tab starts without the tools
where the host allows no such socket (`AllowStreamLocalForwarding no`, or `MaxSessions 1`), and
`mcp.log` in spyc's state directory says why; `^a R` tries again.

## Quick Select — labelled overlay picker

Borrowed from [WezTerm's Quick Select][wezterm-qs]. Press **`^a u`**
to scan the visible pane for matches (URLs, file paths, git SHAs,
IPv4 addresses, plus any custom regexes from `.spycrc.toml`); each
match is overlaid with a 1- or 2-letter label.

[wezterm-qs]: https://wezterm.org/quickselect.html

- **Lowercase label** — yank the match to the clipboard, exit.
- **Uppercase label** — "open" intent:
  - **URL** → hand to the system handler (`open` on macOS,
    `xdg-open` on Linux)
  - **Path** → cursor-jump in spyc (chdir to parent + place cursor); in
    a tab on another host, [the host's file](#files-on-a-host) in the pager
  - **Git SHA** → open the commit in the `show` view (the same
    pager as `gd`; `|` toggles the layout)
  - **Custom pattern** with a `url = "..."` template → fill `{}`
    with the match, then `open`/`xdg-open`
  - Other kinds (IPv4, custom without template) → fall back to
    yank with a flash hint
- **`q` / `Esc`** — exit without action

`^a u` labels the live pane, so leave the `^a v` scrollback first, with
`Esc` in the pane or `^a j` and then `Esc` from the list; spyc says so if
you don't. In an agent that scrolls its own
full-screen view, scroll there and press `^a u`. At the bottom of a
codex or agy pane it leaves out the agent's input box and footer, and an
approval dialog on screen, so a draft you're typing gets no labels.

Custom patterns in `.spycrc.toml`:

```toml
[[scan.patterns]]
name = "jira"
regex = '[A-Z]+-\d+'
url = "https://example.atlassian.net/browse/{}"   # optional
```

Without `url`, uppercase falls back to yank+hint. Bad regexes are
dropped at config load with a warning; a typo never
prevents spyc from starting.
