# Glossary

The words spyc uses in its own sense, and a few that a new user may not know, in
alphabetical order. Each entry is short: the page it links to has the rest.

- **Activity dot**: the mark on a tab that says what its agent is doing. It tells
  working, needs you, done, failed, waiting and idle apart
  ([the marks](features/pane.md#activity-dots)).
- **Agent**: a program that writes code with you, such as Claude Code, Codex,
  Antigravity (`agy`) or zot. It runs in a tab of the pane.
- **Agent board**: the list of every agent in every open project, and why each needs
  you. `Space b` opens it.
- **Agent strip**: two or four rows below a Claude Code, Codex or Antigravity tab,
  with facts about its session such as its model and usage. It is on, with all four
  rows where there is room. `:agent hud off` hides it, so some pages call it the
  agent HUD ([details](config/agent-hud.md)).
- **Archive**: a zip file or a tarball. `Enter` opens one as if it were a directory
  ([details](features/archives.md)).
- **Attach**: connect your terminal, with `spyc attach`, to a spyc that you detached
  from or whose window closed.
- **Background task**: a `!` command that you sent to the background with `^Z`. spyc
  goes on keeping its output, and `:fg` brings it back. Often just "task"
  ([details](features/shell.md#background-tasks)).
- **Capture**: a command you run with `!`, whose output spyc shows in the pager as it
  arrives.
- **Chord**: keys you press one after the other, such as `g` and then `d`. Wait after
  the first, and a popup lists the keys that can follow.
- **Claim**: an agent's notice that it is using something. While a worktree is
  claimed, spyc doesn't remove it. A claim on files is a scope claim: see
  **Scope**.
- **Column**: one of the two file lists you can have side by side, `a` and `b`. Each
  has its own directory, picks and filter. Some pages call it a commander.
- **Detach**: free your terminal while spyc runs on, with `^d` twice
  ([details](features/projects.md#detaching-and-attaching)).
- **Filter**: a pattern you type after `=` to hide the files that don't match, until
  you change directory.
- **Graveyard**: where spyc puts the files you remove. `:undo` brings the last one
  back, and `:graveyard` lists them all
  ([details](features/browsing.md#graveyard--soft-delete-recovery)).
- **Harpoon**: a list of up to nine files or directories that you pin in a worktree.
  `Ha` adds one, and `H1` to `H9` jump to them
  ([details](features/browsing.md#harpoon--pinned-working-set)).
- **Held tab**: a tab that `spyc -r` brings back without starting its program, for example
  because that might send an agent its prompt again. `^a R` starts it
  ([details](features/projects.md#tabs-that-were-given-a-prompt)).
- **Hook**: a command that an agent runs at set moments. spyc's hooks report the
  agent's state, which its activity dot shows.
- **Inventory**: copies of the files you yank, kept until you put them somewhere
  else, even in a later session. `yy` adds a file and `p` puts them all down
  ([details](features/browsing.md#picks-and-inventory)).
- **Jar**: a small process that holds one program and its terminal, so the program
  runs on if spyc crashes or its window closes. Each tab's program has one
  ([details](JAR_PROTOCOL.md)).
- **Leader**: the key that opens the menu for worktrees, projects and the session. It
  is `Space` in the file list and `^a Space` in the pane
  ([the menu](features/projects.md#global-menu-leader)).
- **Mark**: a place you save under a letter. `ma` saves it and `'a` goes back.
- **Mask**: a set of patterns that hides files you seldom want to see. `a` and `o`
  switch the two masks.
- **MCP**: the Model Context Protocol, the way an agent asks a program for things.
  Agents use it to see and drive spyc
  ([details](features/agents.md)).
- **Outline**: the list of a Markdown file's headings, or of a diff's files and hunks, beside the
  text in the pager. `O` shows or hides it ([details](features/pager.md#see-the-outline-beside-the-text)).
- **Overlay**: a program or view drawn over the file list while the pane stays in
  sight, such as the editor `V` opens.
- **Pager**: spyc's built-in viewer, for files, diffs and the output of commands.
- **Pane**: the terminal in the bottom part of the screen, where your tabs are.
- **Pick**: a file you select with `t`. Most commands act on your picks, or on the
  file under the cursor when you have none.
- **Project**: a directory you work in, with its own columns, tabs and settings. One
  spyc can have several open ([details](features/projects.md#projects)).
- **Project home**: the directory a project belongs to, also written
  `PROJECT_HOME`. `Space p` takes you there.
- **Prompt row**: the line where you type a command or an answer, and where spyc shows
  its messages. Some pages call it the status line.
- **Put**: move files from the inventory into the current directory, with `p`.
- **Remote tab**: a tab whose program runs on another machine, over SSH. `:tab @host` opens
  one ([details](features/pane.md#tabs-on-a-remote-host)).
- **Scope**: the files an agent says it is about to edit or merge. Other agents can
  see it, and wait while it merges. spyc itself stops nobody
  ([details](features/agents.md)).
- **Session**: your open projects with their tabs and columns, saved under a name such
  as `SAFFRON_CUMIN`. `spyc -r` brings one back
  ([details](features/projects.md#session-management)).
- **Start directory**: the directory a project was opened in, unless you move it with
  `gS`. `` ` `` takes you there.
- **Status bar**: the line with the session, project, path and branch. It is at the
  top of the screen, or at the bottom if you set `[layout] status_position`.
- **Tab**: one program in the pane, such as an agent or a shell.
- **Worktree**: Git's word for a second working directory of the same repository, on a
  branch of its own. Agents can each have one, and not get in each other's way.
- **Yank**: copy. `yy` copies files into the inventory, and the other `y` keys copy
  text to the clipboard.
