# Agents and MCP

Part of spyc's [feature reference](../../FEATURES.md). How a hosted agent works with spyc: the tools it reaches, the skill that teaches it, and what spyc shows about it.

An agent that runs in spyc's pane can see what you see: the directory you are in, the files
you picked and the filter you set. It can also open a place for you, make a worktree and
say when it needs you. It does all this through **MCP**, the Model Context Protocol, which is
the way an agent asks a program for things.

To set it up:

1. Press `^a c`, which is `Ctrl+A` and then `c`. spyc asks for a command, with `claude`
   filled in unless you have set another. Press `Enter`, or clear it with `^u` and type
   `codex` or `agy`.
2. Answer `y` when spyc asks whether to connect the agent.
3. An agent finds new tools only as it starts, so spyc then says to restart it. Press `^a R`
   and then `y`.
4. Go to the file list with `^a k`, pick a few files with `t`, go back with `^a j` and ask
   "How do these work together?"

This page covers Claude Code, Codex and Antigravity (`agy`). Settings such as
`codex_daemon` under `[pane]` go in `~/.spycrc.toml`. The words spyc uses in its own sense are
in the [glossary](../GLOSSARY.md).

## Connect your agents

spyc asks `[Y/n]` the first time you launch each agent. A yes adds spyc to that agent's own
settings, once, for every project:

- **Claude Code:** the MCP servers it has for you in every project (its user scope), through
  `claude mcp add-json -s user`. If your organization manages the list with a
  `managed-mcp.json`, spyc can't add itself. Whoever looks after that file has to.
- **Codex:** `[mcp_servers.spyc]` in `$CODEX_HOME/config.toml`.
- **Antigravity:** `~/.gemini/config/mcp_config.json`.

It also adds **hooks**, commands that the agent runs at set moments to tell spyc what it is
doing. Claude Code and Antigravity get a status line too, which gives spyc the agent's usage.
Your own status line still shows. When this page says "spyc's hooks", it means both.

If you have just updated spyc from version 3.0.0, restart a Codex that was running then.
Otherwise it loses spyc's tools once another spyc takes over its tab, as after a detach.

### From the command line

**`spyc --install-agents`** does the same without waiting for a launch, and
`--install-agents=agy` for one agent. It writes to these files:

| Agent | Files |
|---|---|
| Claude Code | `settings.json` in `$CLAUDE_CONFIG_DIR`, or else in `~/.claude`, for the hooks and `statusLine`, and its user-scope MCP servers |
| Codex | `hooks.json` and `config.toml` |
| Antigravity | `~/.gemini/config/hooks.json` and `mcp_config.json`, and `statusLine` in `~/.gemini/antigravity-cli/settings.json` |

**`spyc --remove-agents`** takes spyc's part out again and leaves the rest of each file. Run
it before you uninstall spyc.

spyc is careful with your files:

- It writes nothing into your projects.
- A symlinked `settings.json` stays a link. If a file has a mistake in it, so that spyc can't
  read it, spyc leaves it alone and prints why.
- An MCP server named `spyc` that runs something else is never replaced, nor one in codex that
  only connects to a `url`.
- With a `managed-mcp.json`, spyc installs only Claude's hooks. It respects
  `deniedMcpServers` and `allowedMcpServers` in a `managed-settings.json` too. Codex has
  nothing like them.
- Codex's `config.toml` keeps its comments and layout, with two exceptions. Dotted keys of one
  table, such as `tui.theme` and `tui.notifications`, are put together if other lines stood
  between them. Windows line endings become plain ones.

Codex asks you to approve new hooks once, in `/hooks`. From then on they apply in every
project, trusted or not.

### Which spyc an agent reaches

An agent reaches the spyc that launched it, even with several running. So does an agent you
start by typing its name into a shell tab. That tab then follows the agent:

- It shows the agent's activity dot while the agent runs.
- When the agent exits, the tab no longer shows its status or session.
- While you have the agent stopped with `^Z`, the tab reads as a shell.
- spyc saves it as the shell it was launched as.

An agent you start in another terminal, outside spyc, gets no spyc tools. Codex's shared
server is the exception ([below](#codexs-shared-server)).

An agent can outlive its spyc, such as a Claude Code background session when you run
`spyc -r`. It then reaches the restarted spyc. Until a spyc has its tab again, a new
connection of that agent can only read through spyc. It can't act through another project's
spyc.

When you run one spyc inside another's pane, a few of the inner one's agents still act in the
outer one's project. All of them were started or set up by spyc 3.0.0. For which they are,
and how an agent finds the right spyc, see [docs/architecture/mcp.md → "An agent's MCP follows its
pane's jar"](../architecture/mcp.md#an-agents-mcp-follows-its-panes-jar).

### Codex's shared server

Codex can run its sessions on one shared server in the background. Its hooks and tools can't
tell which spyc or tab a session belongs to. So spyc starts Codex with **`--no-daemon`**,
which runs the session on its own.

- To let it join the server anyway, set **`codex_daemon = true`** under `[pane]`. Codex's tabs
  then have no reliable activity dot, and spyc can't tell which tab a tool call came from.
- A Codex you type into a shell tab joins the server unless you start it with
  `codex --no-daemon`. Its tab shows Codex, with a dot that only follows whether text
  appears. `:why-status` says how to do better.
- A session on the server never lights another tab's dot, or answers for another tab. One
  started in a project's directory can reach the spyc that has that project open, even from
  outside spyc.

More: [`docs/HARNESS.md`](../HARNESS.md) → "codex's shared daemon".

### Codex without spyc's tools

Codex had a bug in which `/review` hangs at the first spyc tool call
([openai/codex#25856](https://github.com/openai/codex/issues/25856)). If you meet it, set
**`codex_mcp = false`** under `[pane]`. A project's own `.spycrc.toml` can't set it. Codex
then has no spyc tools, but its activity dots go on working. Other agents aren't affected.

## MCP server (Claude, Codex, and Antigravity integration)

These are the tools an agent has. You don't call them yourself: ask the agent, in your own
words. The names and arguments are here for when you read what an agent did, or write
instructions for one. Each tool acts on the project that the agent's tab belongs to. Only
claims on files are shared by every open project. An agent in a tab on another host has
only [a part of these tools](pane.md#spycs-tools-for-an-agent-on-a-host).

When an agent changes what you see, spyc says so on the prompt row, such as
`[mcp] navigated to …` with the folder. If you are in another project at the time, it is
only in [`:events`](shell.md#the-sessions-event-log). When the agent names a file, `gf` or
`gF` takes you to it.

### See where you are

- **`get_spyc_context`** tells the agent your directory, the file under the cursor, your
  picks, the inventory, the filter, the Git branch, `project_home` and `session_name`. It
  gives the running spyc's `pid` and `version` (`<x.y.z> (<git-sha>)`) too. If a tool the
  agent expects is missing, that spyc is older than the agent thinks: restart it. From an
  agent's tab, there is more:
  - `pane` is the agent's own tab: its id, number, label, directory, worktree and branch. So
    an agent in one worktree knows that, whichever one you are looking at.
  - `project` is that tab's project: its id, label and home, and whether you are in it.
  - Both are left out when that worktree's disk doesn't answer within a few seconds.
- **`get_file_content`** reads a text file of up to 100 KB. It refuses a larger one.
- **`get_pane_info([pane_id], [all])`** says what a tab runs, as [`:pane-info`](pane.md)
  does: its label, id, project and agent, the command spyc started with its pid and age, its
  jar, and the program in front of its terminal with its pid, command line and directory. Each
  has its version, if it is known, and spyc's own is there too. It answers for the agent's own
  tab, for another tab of its project by `pane_id`, or for all of them. When the jar doesn't
  answer within a few seconds, the program in front is "not known yet". An agent that has no
  tab in spyc must say which tab it means: it never gets the one you happen to be in. If it
  belongs to no project, it can read no tab.

### Say how it is going

- **`report_status(status, [pane], [ttl_ms], [note])`** sets the [activity dot](pane.md) of
  the agent's tab: `working`, `blocked` when it needs you, `done`, `waiting` when background
  work will wake it (`note` says which), or `idle`. spyc trusts this over what it guesses
  from the output. A report lapses after a while unless the agent repeats it. But `blocked`
  stays until you answer, or a newer report replaces it.

- **`post_to_board(text, [kind], [body], [answers])`** posts one line of 300 characters at
  most for you and the project's other agents to read on the
  [agent board](projects.md#what-an-agent-says): what the agent
  is starting, a `result`, or a `question`. `body` is a whole result of 20,000 characters at
  most, which you [open from the board](projects.md#read-a-whole-result). `answers` is the
  number of the post that this one answers. A text that is too long is refused, never cut. A post doesn't touch the dot and notifies nobody. A tab can
  post 10 times a minute and 30 times an hour. After that, the refusal says how long to
  wait. The same words of the same kind twice in a row in one thread make one post. spyc
  keeps the posts on disk for thirty days, or fewer once there are more than 4 MB of them,
  on [the project's board](projects.md#the-projects-board), and answers the agent once its
  post is there. A project with no home folder keeps them only while spyc runs.

- **`read_board([id], [since])`** gives the agent what
  [the project's other agents posted](projects.md#agents-read-each-others-posts) and it
  hasn't read yet: 20 titles at most. `id` gives one post whole with the titles that answer
  it, and `since` the titles after a number. It answers at once and never waits for a post.
  A tab can read 10 times a minute.

An agent can report its status, post, read the board, claim files and wait for others' claims only in the
name of its own tab. A call that names another tab is refused. So is one for a tab that has closed,
one whose `pane` is no tab's number, or one from an agent with no tab. It never lands on the tab you are in. How reports, hooks and
interrupts combine: [`docs/AGENT_ORCHESTRATION.md`](../AGENT_ORCHESTRATION.md).

### Share files with other agents

When several agents work at once, each can say which files it is on. That is a **scope
claim**. It is advice: spyc never stops a merge itself.

- **`register_scope(paths, intent, [pr], [note])`** adds a claim: the files or patterns the
  agent works on, and whether it is `editing` or `merging`. The list marks a claimed file
  `=`, or `#` for several agents. The status bar names the agent that claimed the file under
  the cursor, and the file's menu, or a click on the mark, goes to its tab ([how a claim is
  matched](../AGENT_ORCHESTRATION.md#inspecting-it)).
- **`list_scopes`** lists the claims of every open project.
- **`wait_for_scope_clear(paths, [timeout_ms])`** waits until no other agent has a `merging`
  claim that matches, so that merges go one after the other. A claim matches if it has the
  same text, or if one is a pattern that fits the other. So `src` doesn't cover `src/a.rs`,
  but `src/**` does. It waits 5 minutes at most, or up to 10 if the agent asks. The
  agent can call other tools meanwhile, and the wait ends if the agent cancels it.
- **`release_scope(id)`** ends a claim. No later claim gets its number while spyc runs.

spyc saves the claims with the session, so `spyc -r` brings them back. A claim ends when its
tab closes, when spyc removes the worktree it is in or when you drop it from the file's menu. `:agent list` shows the agents, and `:agent registry` their claims.

### Move around and pick for you

- **`navigate_to`** goes to a directory, or puts the cursor on a file. `~` and a whole path
  are this machine's, also while your list is on another host. The answer comes once
  the folder has opened, or says why it didn't. If its disk takes longer than 5 seconds, the
  answer says that the folder may still open. While a folder that you, the user, asked for
  is opening, spyc refuses this tool and `open_worktree`.
- **`set_filter`** sets or clears the list's filter. **`pick_files`** adds the files that
  match a pattern to your picks. Both are refused while a folder opens.
- **`clear_picks`** clears all picks.

### Worktrees

A worktree is a second working directory of the same repository, on a branch of its own. Each
agent can have one, so they don't get in each other's way.

- **`create_worktree(branch, [base], [open])`** makes one beside the repository, in
  `<repo>.worktrees/<branch>/`, and returns `{branch, path, commit}`, where `commit`
  is the one it starts at. It uses the branch if there is one. If not, it starts one from
  `base`, or else from the default branch. A `base` that names no commit is refused, also for
  a branch there is, and so is a short hash that several commits have, or a name that a
  branch and a tag have for different commits: `refs/heads/v1` or `refs/tags/v1` says which.
  `HEAD` is that of `PROJECT_HOME`, not of the agent's own worktree. `open` shows it in
  column `b`.
- **`list_worktrees`** lists them, each with its branch, how much in it is uncommitted,
  whether it is merged, and the reason given if it is claimed.
- **`claim_worktree(path, [reason])`** keeps any session from removing a worktree, until
  **`release_worktree(path)`**. A worktree another agent has claimed is refused, and the
  answer gives their reason. An agent that claims its own again is told it has it, also after
  `^a R` started it again in its conversation, or after spyc restarted. When
  spyc can't tell whose a claim is, such as one made with `git worktree lock`, it is
  refused too. A release works for anyone, since an agent that crashed leaves its claim
  behind, and it says whose claim it took away.
- **`open_worktree(path)`** opens one in column `b`, the second file list, while your first
  list, column `a`, stays put.
- **`remove_worktree(path)`** removes one. **`clean_worktree(path)`** is another name for it.

`create_worktree` and `list_worktrees` use the repository that `PROJECT_HOME` is in. The
others act on whatever worktree the path names. A project without a
`PROJECT_HOME` uses its start directory. If there is no repository there, or only a `.git`
that isn't one, spyc takes the one that the agent's tab is in. It never takes the one you
happen to be browsing. A relative path given to the other tools starts from `PROJECT_HOME`
too, or from the start directory.

**What removing one keeps, and what it doesn't:**

- **Files that Git ignores, such as `.env`, are gone for good.** Copy them out first if you
  need them.
- What is uncommitted or untracked goes to the graveyard first, as
  `<worktree>-<timestamp>`, so you can get it back.
- The branch goes only if it is merged. It also stays if you are browsing in that
  worktree at the time.
- A claimed worktree is refused. So is one with something in it that spyc can't look at, such
  as a folder that is closed to you and that Git doesn't ignore. The answer names it.
- One with commits that nothing else has is refused too: made while on no branch, or in a
  submodule and not pushed. The answer names a commit. Give it a branch, or push it. A submodule
  that was only fetched and checked out, at a tag or with `--depth 1` too, is no reason to stay.
  If you worked in one and it is now at a tag that no branch of its remote has,
  `git fetch origin "refs/tags/*:refs/remotes/origin/tags/*"` in it shows that the remote has it.
- One is refused while a `git rebase --autostash` or `git merge --autostash` in it has changes
  set aside. Finish it or abort it, and they come back.
- A column that shows it goes to `PROJECT_HOME`.
- If a program still writes there, such as a build into `target/`, or an ignored folder is
  closed to you, some files can be left, and the answer says where. If a removal was cut
  short, calling it again finishes it.

**When an agent opens column `b`:**

- The answer comes once the folder has opened, or says why it didn't. Until then you stay in
  the column you are in.
- If you are typing in the pane, you stay there. If you are in the file list, the keyboard
  moves to `b`, unless you are opening a folder in `a`.
- After that, `navigate_to`, `pick_files` and the searches act on `b`.
- If `b` showed a preview, spyc sets it aside. `^s x` in the file list closes `b` and brings
  the preview back, read again from the disk. When you open `b` yourself, with `^s n`, a
  preview there closes. `^s x` then closes your list, and `^s r` opens the list again, not the
  preview.
- If `b` was a list of your own, the agent's list takes its place. `^s x` closes the agent's,
  and `^s r` then opens yours as it was.

If a worktree is deleted in any other way, a column that shows it goes to `PROJECT_HOME`, or
to the nearest folder above that is still there. spyc says `directory not found, …`.

### Search

- **`search_paths(query, [limit])`** finds files by name, ranked as `F` ranks them.
- **`search_content(pattern, [limit])`** searches the text of files with a regular
  expression, as `:grep` does. It returns `{path, line, col, text, cut}` for each match.
- **`search_picks(pattern, [limit])`** searches only the files you picked.
- **`search_inventory(pattern, [limit])`** searches only the files in your inventory, even
  those from an earlier session. It reads each file where it came from, as it is now, not
  spyc's copy.

The first two look in the worktree of the column you are in. If that isn't in a repository,
they look in `PROJECT_HOME`, or else in the column's directory. They leave out what
`.gitignore` names. The other two read just the files listed, ignored or not.

None of them downloads what [isn't on your Mac](browsing.md#files-that-arent-on-your-mac). If
something was passed over, the answer ends with `{not_on_this_mac: {files, folders}}`, how
many. `get_file_content` is asked for one file by name, so it does download that one.

### Git

- **`git_status`** gives `{path, staged, unstaged, untracked}` for each changed file, by path.
- **`git_log([limit])`** gives recent commits, as `{short_id, author, time, subject}`.
- **`git_diff([cached], [unstaged], [base], [paths])`** gives a diff, for the whole worktree
  or only for `paths`, where `.` is the whole worktree. An agent uses it to review its own changes before it commits:
  - by default, everything that differs from the last commit, new files too (`gd`)
  - with `cached:true`, what is staged (`gD`)
  - with `unstaged:true`, what changed since it was staged (`gu`)
  - with `base:"main"`, everything the branch changed since it left `main`, committed or not
    (`gm` and `:diff`)

`paths` are files or folders, not patterns such as `*.rs`. Each is a whole path, or goes by
`root`, or by the worktree's top if there is no `root`. A path that names nothing or is
outside the repository is refused. So is one in a submodule or in another worktree inside this
one, such as `.claude/worktrees/x`, and the refusal says which `root` to use. A staged rename
is found by either of its names.

An empty diff means that there is no change it can show. It says nothing of:

- ignored files
- a new link to a folder, or what is behind a link
- what a submodule hasn't committed
- another worktree inside a folder you name
- on a Mac, a name written in other capitals than Git has

### Work in another worktree

`get_file_content`, `search_paths`, `search_content`, `git_status`, `git_log` and `git_diff`
follow the column you are in. An agent that works in another worktree should give that one's
absolute path as **`root`**, as `create_worktree` and `list_worktrees` return it. The three
`git_` tools take any directory in a worktree, and answer for the whole worktree. If the
directory is in no repository, they say so.

A call with a value of the wrong type, such as `limit: "5"` or `open: "true"`, is refused, and
the refusal names it. So is a call whose `arguments` are a string or a list, and one with an
argument that the tool doesn't have: the refusal lists those it has, the closest first. A
whole number can be written `5` or `5.0`, and is 0 or more. `git_diff` and the scope tools take
one path alone as a string too, but not a list written as text.

### Text that spyc didn't write

A file name, a branch, a commit's subject, a tab's label or another agent's claim could hold
characters meant to mislead an agent. So spyc gives an agent control and format characters as
codes, such as `\u{202e}`. Most tools that return such text say so in their description.

- Nothing is cut, and spyc keeps the text as it is everywhere else.
- A path or branch that the agent hands back with its codes still names the same one. If a
  name really holds such a code, its backslash comes as `\u{5c}`, so that the two stay apart.
- Some emoji and Persian words are held together by invisible joiners. One or two of those
  in a row stay as they are.

A file's own text comes as it is, from `get_file_content` and in the lines of a `git_diff`.
In the diff's headers, file names have the codes. The `text` of a search match is the line
with its tabs, so an agent can use part of it in an edit. It has the codes too, and stops at
400 characters: `cut` says when.

## Installable agent skill

A **skill** is a guide that an agent reads when it needs it. spyc's teaches an agent to work
with spyc: when to use its tools rather than the shell, how to report its status, and how to
share files with other agents.

```sh
spyc --install-skill
#  → ~/.claude/skills/spyc/          (Claude Code; honors $CLAUDE_CONFIG_DIR)
#  → ~/.codex/skills/spyc/           (codex; honors $CODEX_HOME)
#  → ~/.gemini/config/skills/spyc/   (agy / Antigravity)
```

That writes the same guide into each agent's **personal** directory. So it applies in every
project, and no repository changes.

If you set `$CLAUDE_CONFIG_DIR`, spyc puts Claude's copy there. One that is in `~/.claude`
already stays as it is, and spyc names it. If the variable isn't an absolute path, spyc
writes no copy for Claude and says why.

| File | What it covers |
|---|---|
| `SKILL.md` | Starting with `get_spyc_context`, when to use spyc rather than the shell, reporting status, sharing files, and the traps |
| `references/worktrees.md` | The life of a worktree, claims on worktrees and files, and branches kept after a squash merge |
| `references/search.md` | Which of the four searches to use, and `root` |
| `references/git.md` | What `git_diff` can compare, and when to use the shell anyway |

Agents get a short version without the skill: which tools to prefer, how to name their own
worktree, claims, safe cleanup and status. It is short because an agent may repeat it
beside each tool.

### Keep it up to date

When spyc's skill differs from the one you installed, as after an update, it asks `[Y/n]`
once as it starts, for all agents together. It asks only if you have installed the skill. A
yes writes it again for every agent that has it, and never for one that doesn't.

If you say no, spyc asks again only when the skill itself changes, not at each new version.
The question waits for `y` or `n`. Any other key, or a click elsewhere, makes the border
pulse so that you see it.

**What you wrote stays.** You may have edited spyc's skill, or have one of your own named
`spyc`. `spyc --install-skill`, `:skill update` and `:skill remove` leave it as it is and
say so. `:skill` then opens a page that names its directory and what you can do:

- Move it away, then install spyc's.
- Type `:skill update replace claude`, or `codex` or `agy`. It puts spyc's skill in the place
  of that agent's copy. `Tab` completes the name. Without a name it replaces your copy if you
  have only one. If you have more, it does nothing and asks you whose.

Your copy goes to the [graveyard](browsing.md#graveyard--soft-delete-recovery) first, the
whole folder as it was, and `:graveyard` lists it. If it can't go there, it stays where it is.

A yes to the question at the start replaces your edits only if the question warned you of
them. Then it does so for every agent that has the skill, and those copies go to the
graveyard too. spyc never replaces or removes notes of yours in other files there.

**If the `references` folder in your copy is a link**, as a dotfiles manager can make it, spyc
replaces nothing and names the link. The graveyard would keep the link and not the files it
leads to. Move the link away and try again. The whole `spyc` folder can be a link.

| Command | What it does |
|---|---|
| `:skill` or `:skill status` | Shows the installed version, and whether it is behind, edited or not spyc's |
| `:skill update` | Installs it now, or updates a copy you haven't edited, for all three agents. It also forgets that you said no |
| `:skill update replace` | Does the same, and replaces the copy you wrote or edited, if there is only one |
| `:skill update replace AGENT` | Replaces the copy you wrote or edited for that agent, and leaves the others |
| `:skill remove` | Deletes spyc's files from the three directories above, without asking. A directory goes only once it is empty |
| `:skill ask` | Forgets that you said no, so the next launch asks again |

## Native agent HUD

Under an active Claude Code, Codex or Antigravity tab there are four rows about its session,
once spyc's hooks are installed or the agent has a conversation. This is the **agent strip**,
also called the HUD. Its rows are the agent's state, its usage, its tools, and its mode or its
subagents.

- **`:agent hud compact`** keeps the first two rows, **`:agent hud off`** hides it and
  **`:agent hud full`** brings all four back. This holds in every project, for the session.
- **A right-click** on the strip offers the same.
- **`[pane] agent_hud`** in `~/.spycrc.toml` sets it for good.
- **`:agent hud dump`** (or `info`), or a double-click, shows where each figure comes from,
  how old it is, and a count for each tool. You can save that.
- **A drag** across the strip copies its text.

The agent keeps at least 14 rows, or 6 if you chose `compact` or `full` yourself. So a small
or narrow pane has the compact strip, or none. `:agent hud off` also stops spyc from
collecting the figures. The strip's settings in full: [Agent
HUD](../config/agent-hud.md#agent-hud--pane-agent_hud).

### What the rows show

- **State:** the activity dot, the session and the model. At the end is what a `waiting` agent
  waits for, or what a blocked one asks about: `Bash`, `question`, `plan` or `command`. With
  `[notify] blocked_detail` you see more, such as `Bash · Run the test suite`
  ([notifications](../config/notifications.md)).
- **Usage:** how full the agent's context is, and its limits. What spyc can't know is marked,
  not guessed.
- **Tools:** how many calls, how many failed, which run now, and the three tools used most,
  each marked for its own failures. For Codex, it counts recent calls only, and doesn't show
  those that run.

While the agent is idle, the figures go dim once they are a minute old.

### Limits and when they reset

For Claude Code and Antigravity, the usage row shows the tokens in the context, the
percentage of the window they fill, and how much of the five-hour and seven-day limits you
have used. The figures come through spyc's status line, so they need spyc's hooks. Each
limit shows when it resets, as a time (`↻3:40pm`, `↻Thu 9am`). To see the time left instead,
set `agent_hud_resets = "countdown"` under `[pane]`.

A Claude Code tab shows only the limits that its own Claude reported, since tabs can use
different accounts after a `/login`. Until it has reported, it shows none.

### In a Claude Code tab

- **`todo`** shows completed over total once Claude has a task list, with how many are in
  progress.
- **The subagents it runs** are at the end of the `agents` row, each with its type and the
  tool it uses now, such as `Explore · Grep`. One that ends says `done` or `failed` for a
  minute. It shows at most four, and then `+2 more`. The compact strip counts those that
  run: `subagents 2`.
- **`org Acme Corp`** is the organization you are logged into, and follows a `/login`. If the
  tab uses another credential, it shows that: `auth api key` for an approved
  `ANTHROPIC_API_KEY`, or a cloud provider. The compact strip has no room for this.
- **In Code Mode,** where Claude writes scripts that call its tools, `scripts 41 ✗2 ◐ 1` is
  the scripts that started, failed and still run. `calls/script` is the average number of
  tool calls in each, and `122 in scripts` how many of the calls they made.

### In an Antigravity tab

- While it works, the fourth row reads `thinking` and the newest words of its reasoning, once
  there are some in this turn. **`^a t`** shows all its thinking in the session.
- Otherwise that row shows what applies: `background`, `queued`, the approval mode, `sandbox`,
  the `plan` tier and the subagents that run.
- `t/s` is the speed of its last step.
- `argon` is Google AI Pro's weekly limit, once half is used. On an Argon model it is the `7d`
  figure.
- With `"countdown"`, a time after `~` is a guess at when the limit runs out. It shows when
  you are using up the limit too fast to last until its reset.

## Claude's vim mode and `Esc`

With `/vim` on in Claude Code, `Esc` in INSERT mode goes to NORMAL mode. In NORMAL mode, `Esc`
interrupts Claude. If you use vim, you press `Esc` without thinking, and could stop Claude's
work by mistake. So while a Claude tab is `working` and isn't in INSERT mode, spyc holds back
a plain `Esc`, or `^[`, which is the same key to Claude:

```
`Esc` blocked: claude is working in vim NORMAL mode. `Shift-Esc` interrupts it.
```

To interrupt on purpose:

- **`Shift-Esc`** works on a terminal that can tell it from `Esc`, such as Ghostty, Kitty or
  WezTerm. On another, the message names `^a Esc` instead.
- **`^a Esc`** works on every terminal, and in any tab.

Everywhere else `Esc` goes through: in INSERT mode, with `/vim` off, when Claude isn't
working, and in other agents' tabs. So `Esc` still answers a permission question.

If you press `Esc` twice in INSERT mode, or hold it down, the first one leaves INSERT mode and
spyc holds back the rest. A tool that shows nothing for many minutes makes no difference: spyc
holds `Esc` back until Claude's turn ends. After you answer a question, though, it may go by
what Claude shows, and `Esc` goes through once that has been quiet for two seconds.

spyc learns the mode from its status line for Claude, so this works only with spyc's hooks
installed ([Agent orchestration](../AGENT_ORCHESTRATION.md)). Without them, every `Esc` goes
through. The mode reaches spyc a moment late, so an `Esc` right after `i` can still be held
back. And if you press `Esc`, move with `h` or `w` and press `Esc` again at once, the second
one still interrupts Claude.

After `^d`, `:upgrade`, `:detach` or `:attach`, spyc still knows the mode of a Claude that ran
on. After a crash, or in a Claude that you start again, it doesn't, and every `Esc` goes through
until Claude next updates its status line. The same goes for a Claude that you started from a
shell.

If Claude's turn ends in the moment when one spyc takes over from another, spyc learns of it
from Claude's session file, which it reads while the [agent strip](../config/agent-hud.md) is
shown. With the strip off, it can hold `Esc` back in a Claude that has finished, until Claude
next reports or you press `Shift-Esc` or `^a Esc` once.

If you don't use `/vim`, spyc never holds `Esc` back. To turn this off with `/vim` on, set
[`claude_esc_guard = false`](../../CONFIGURATION.md#claudes-vim-mode--pane-claude_esc_guard)
under `[pane]`.

## Copy an agent's last answer

**`:copy-answer`** puts the last answer of the agent in this tab on the clipboard and says how
long it is: `copied claude's last answer (41 lines)`. You get the Markdown the agent wrote, not
the lines on the screen. Tool calls, thinking and what a subagent said are left out.

- To type it from the agent's pane, go to the file list first with `^a k`. You can give it a
  key there: `map <F7> command copy-answer` in the [keymap](../config/keymap.md).
- While the agent works, you get its last whole answer, and spyc says that it is still working.
  That can be a line it wrote between two tool calls. The same goes if you stopped it in the
  middle of an answer: you get the one before.
- An answer you took back with a rewind doesn't count once Claude Code has your next prompt, nor
  in Codex once you went back.
- If you copy something else while spyc is still reading, that stays on the clipboard.
- spyc reads the answer from the agent's own record of the conversation, so this works with
  Claude Code, Codex and Antigravity. The agent has to tell spyc which conversation
  the tab has, so say yes when spyc asks at its first launch, or run `:hooks on` with its name.
  For another agent, a tab on another host or an agent that has given no answer yet, spyc says why
  and leaves the clipboard as it is.
- If you go to another conversation in the same tab, Claude Code's is known at once. Codex and
  Antigravity tell spyc of it with your next prompt: until then you get the last answer of the
  conversation before.
- Over SSH the text goes to your own terminal, which takes about 56 KB at most. For a longer
  answer spyc says so: see [`[clipboard]`](../../CONFIGURATION.md#clipboard).

## Agent image gallery — what you actually pasted

When you paste an image, an agent shows only a label such as `[Image #3]`. **`^a g`**, or
`:images`, lists the images that the agent in this tab has received, so you can check them.
It opens over what you were doing:

```
 ▸ #1    jpeg    485 KB  it would be helpful to show the creation date…
   #2    png      77 KB  all numbers should be presented as "human friendly"
   #3    jpeg    493 KB  columns in tables should be space aligned nicely:
```

- **`j`** and **`k`** move, and **`Enter`** or **`i`** shows the image full-screen.
- **`1`** to **`9`** shows the image in that row, counted from the top.
- **`q`** closes the list.

Full-screen, `y` copies the image, `Y` the start of the prompt it came with, `s` saves it,
`b` shows it as base64, `o` opens it in your system's viewer and `q` closes it.

spyc reads the list from the agent's own record of the conversation. So it is still there
after a restart of spyc, `claude --resume`, a Codex resume or fork, or `agy --conversation`.

### Before you send

An image you have pasted but not sent yet comes first in the list:

```
   📎 unsent  1920×1080  412 KB  just now
```

The agent reads your clipboard itself when you press its paste key: `^v` for all three, and
also `Ctrl+Alt+V` for Codex and `Alt+V` for Antigravity, on a terminal that passes them on.
spyc reads the clipboard at the same moment and keeps a copy. The agent's paste isn't
changed. In a shell tab, spyc doesn't look. For an agent on another host, it
[sends the image there](pane.md#paste-an-image-to-an-agent-on-a-host) instead. It keeps no copy, and
no preview shows.

While an image waits to be sent, a small preview of it shows in the bottom right corner of
the tab's pane, above the agent's prompt:

```
 ⏺ Done. What next?                                           ┌──────────────┐
                                                              │              │
                                                              │  (the image) │
                                                              │              │
                                                              └──────────────┘
 ─────────────────────────────────────────────────────────────────────────────
 ❯ what is wrong in this one? [Image #1]
```

A click on it opens the image full-screen. With several unsent images it is the newest, and
its border says `2 of 2`.

It goes when you send the message, or when you take the image out of the message again. spyc
sees the second by the image's label, while your message is one or two lines long. In a
longer message the preview stays till you send it. Codex gives the images that are left new
numbers, so with Codex or agy the previews go once the message has no image at all.

It hides while the agent has a question in the place of its prompt, and while another tab, a
menu, a pager or the tab's scrollback is in front. Nor does it show where the pane has no room
for it: in a pane under 45 columns, or one without some 5 to 12 rows above the prompt, as the
size of the pane and the shape of the image have it.
On a terminal that can't show images it is drawn in blocks of colour, which is enough to tell
one screenshot from another but not to read it. With no colours (`NO_COLOR`) it shows only in
iTerm2 and in terminals with Sixel images.

If the box is there with no image in it, say after you attach to tmux from another terminal,
press `^L` in the file list. spyc then sends the image again.

These copies are only in memory, unless you save one or open it with `o`. They end with spyc:
after `:upgrade`, an image can still be in the agent's message with no preview. They go when you
press `Enter` in the tab, even an `Enter` that doesn't send the message, such as one that
picks from a list. `Shift+Enter`, `Alt+Enter` and `Ctrl+Enter`, which start a new line, keep
them. Once it is sent, the image is in the agent's record. To turn off both the copies and
the preview, set `preview_pasted_images = false` under `[pane]`.

### Labels and repeats

- The list shows the agent's label, or spyc's own number for an image without one. The
  agent's count starts again when a conversation is cleared or resumed, so two images can
  have the same label. Full-screen shows both: `image 3 (agent #3)`.
- An image that you sent in two messages appears twice, except in Claude Code, which has it
  once. If the agent recorded one attachment in several ways, it still appears once.
- A forked Codex session lists its parent's images up to the fork. An image Codex kept in its
  record opens even after its temporary file is gone. If one can't be read, spyc says why
  when you open it.
- For an agent other than these three, spyc says that it can't read its record.
