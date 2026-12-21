# 1i. cmux — the Mac terminal that set the attention bar (2026-12-12)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

[cmux](https://github.com/manaflow-ai/cmux) ([cmux.com](https://cmux.com)) is a
native macOS terminal for running many coding agents at once, written in Swift
and AppKit on libghostty, from the same Ghostty project whose VT library spyc
binds (`spyc-vt-sys`). Manaflow, Inc.; its YC profile lists the company as
Summer 2024, three people in San Francisco, founded by Austin Wang and Lawrence
Chen. The app is **GPL-3.0-or-later**; its server parts (the web app, relay and
cloud services) are **BUSL-1.1**, so GitHub shows the licence as "Other".
Created 2026-01-28, on 2026-12-12 it stands at **29,163★ and 2,742 forks**, 260
contributors and about 22,500 commits on main.

It is a fifth of Orca's size ([§1h](orca.md)) and smaller than herdr ([§1a](herdr.md)). The classic app
is quieter: `main` took 6,642 commits in September, 1,796 in October, 1,038 in
November and 463 in the first twelve days of December, and no stable release has
shipped since v0.65.2.2 on 2026-10-27. The work moved to cmux NEXT: its branch,
`feat-cmux-next`, took 37,508 commits in October and 29,191 in November, and
about 23,000 merged pull requests in November alone, much of it written by
agents. Most of the 1,053 GitHub releases of the last 60 days are build
artefacts. The tracker holds 5,883 open issues against 6,797 closed and 9,392
open pull requests, and 646 of its 1,498 `bug` issues are open, but much of it
is written by bots and agents (`github-actions[bot]`, `cmux-bot[bot]`, labels
such as `model:claude-opus-5-5`), so its counts overstate what users file.

> **Provenance.** Counts from the GitHub API on 2026-12-12
> (`repos/manaflow-ai/cmux`, the contributors and commits `Link: rel="last"`
> page counts for `main` and `feat-cmux-next`, `search/issues` and
> `search/commits` totals, every page of `/releases`). The README and the repo's
> `docs/agent-hooks.md`, `docs/notifications.md`, `docs/local-tmux.md` and
> `daemon/remote/README.md` read whole; the cmux.com docs pages (SSH, iOS,
> session restore, API, configuration, TUI, NEXT and `cmux server`, pricing)
> read on the same day, and the TUI's build manifest from files.cmux.com. Issue
> and PR text from `gh api`, HN items from the Firebase item API for author and
> timestamp, and two blog posts fetched whole with each quoted sentence matched
> exactly. Reddit refused automated fetches, so no Reddit thread is used. The
> funding amount was not checked.

## What it is

A Mac app (macOS 14 or later) whose window holds workspaces, shown as vertical
or horizontal tabs, each with split panes. The sidebar shows each workspace's
git branch, linked pull request, working directory, listening ports and latest
notification. A right-hand sidebar holds a file explorer (a file tree with git
status; create, rename and move to trash; it works over SSH too), files open in
a built-in editor, and a diff viewer opens on a key.

- **Attention is the product.** A pane that needs you gets a blue ring, its tab
  lights up and macOS posts a notification; ⌘⇧U jumps to the latest unread.
  Notifications come from OSC 9, 99 and 777, from `cmux notify`, and from agent
  hooks, which tag each one `turn-complete`, `needs-permission` or
  `idle-reminder`. Since [#7129](https://github.com/manaflow-ai/cmux/pull/7129)
  (2026-07-02) cmux reads the `background_tasks` list in Claude Code's `Stop`
  payload and holds back "done" while work is pending, the same signal spyc's
  `waiting` dot reads ([§3](../COMPETITIVE_REVIEW.md#3-unmet-needs--roadmap-ranked), need 2).
- **It wraps `claude`.** A `claude` on `PATH` inside cmux adds its hooks with
  `--settings` and a generated `--session-id`, then runs the real binary, so
  nothing is written to `~/.claude/settings.json` by default. `cmux claude-hook
  install` writes them there for sessions started elsewhere, and `cmux hooks
  setup` writes into Codex's, Gemini's, Cursor's and other agents'
  configuration. `cmux claude-teams` runs Claude Code's teammate mode behind a
  `tmux` shim so teammates open as native splits.
- **Everything is scriptable.** "Every action is available through the cmux CLI
  and a Unix socket: create workspaces, open split panes, send input, read
  screen contents, take screenshots, and drive the in-app browser."
  `read-screen`, `capture-pane`, `send` and `send-key` let a process read and
  type into other panes. By default only processes started inside cmux may
  connect.
- **A browser pane** (WebKit) with an API for agents (accessibility snapshot,
  click, fill, evaluate), which imports cookies and sessions from more than 20
  browsers.
- **Remote over SSH.** `cmux ssh user@host`
  ([#1296](https://github.com/manaflow-ai/cmux/pull/1296), March 2026, in
  v0.63.0) uploads a checksummed `cmuxd-remote` helper to the host; agents run
  there and their notifications show in the local sidebar. Since June
  ([#4807](https://github.com/manaflow-ai/cmux/pull/4807), v0.64.11) a daemon on
  the host keeps those sessions through a reconnect and an app relaunch,
  optionally over mosh. A beta iOS app attaches to terminals on a running Mac
  and needs a cmux account.
- **Persistence on the Mac.** Quitting saves the layout, working directories,
  best-effort scrollback and browser history; on relaunch each agent is started
  again with its own resume command and the session id its hooks saved. cmux
  "does not checkpoint arbitrary live process state". Local programs outlive the
  app only with opt-in `cmux local-tmux` (or `local-zellij`), where a tmux
  server owns the shells and survives a quit, crash or update but not a logout
  or reboot.
- **Two more products.** cmux TUI, "a Rust terminal multiplexer for macOS,
  Linux, and Windows" on libghostty-vt, with a headless mode that keeps
  terminals running for a later attach; its install script fetches builds from
  files.cmux.com (the latest built 2026-12-11), while the npm package stopped at
  0.13.4 in September. cmux NEXT, in preview: a Swift app on a Rust core for
  Apple Silicon, with Chromium tabs, an agent supervisor called Chief, an MCP
  server, and diff comments "the agent answers in place"
  ([#53688](https://github.com/manaflow-ai/cmux/pull/53688)). Its `cmux server`
  runs on "a Linux box or Mac" as a service, and the agents there "keep running
  when you log out, when the network drops, and after a reboot".
- **Money and data.** The README says "cmux is free, open source, and always
  will be". Paid plans add cloud VMs and the iOS app: Plus $15 a month, Pro $50,
  Max $200, Team $60 a user. PostHog telemetry is on by default
  (`app.sendAnonymousTelemetry`; anonymous when signed out, tied to the account
  when signed in; no terminal content, its docs say).

The GUI app has no Linux or Windows build. "Linux support?"
([#330](https://github.com/manaflow-ai/cmux/issues/330), 221 reactions) is the
tracker's most-reacted issue, and the Windows request
([#1012](https://github.com/manaflow-ai/cmux/issues/1012), 53) is second.

## What users actually say (verified)

The praise is for the attention features and the feel of a native Mac app:

> "I switched to cmux from Ghostty, and it's my daily driver. Past two or three
> agents, the rings are what I use. A tab lights up, I stop the light work, deal
> with it, and go back." — Alex Dunlop,
> [blog](https://www.alexdunlop.com/writing/best-terminal-for-claude-code),
> 2026-06-22 (updated 2026-10-30)

> "the other 50% use (claude code + codex cli) on cmux -- a ghostty based
> terminal that adds some bells and whistles, literally for notifications when
> claude is done." — vadepaysa,
> [48559650](https://news.ycombinator.com/item?id=48559650)

> "I found orca way to cluttered and overkill. Cmux feels very lightweight." —
> whyho, [50151465](https://news.ycombinator.com/item?id=50151465), replying to
> Reebz's Orca comment in [§1h](orca.md)

> "really just having workspaces with colors and todos that survive a refresh
> makes it worth it if you run a bunch of agents at one time" — pwillia7,
> [50151619](https://news.ycombinator.com/item?id=50151619)

The maintainers' favourite-feature poll
([#469](https://github.com/manaflow-ai/cmux/issues/469), closed 2026-09-30) put
vertical tabs first with 55 thumbs-up; the socket API took 22, the browser and
splits 20 each, and notification rings 19.

The criticism sorts five ways:

- **Memory.** The "80 GB" in [§1](../COMPETITIVE_REVIEW.md#1-the-landscape)'s old row was one release: 0.64.8 leaked on
  macOS 15 and older ("Memory keeps growing, reaching 80G — the system goes
  OOM", [#4529](https://github.com/manaflow-ai/cmux/issues/4529)), was pulled,
  and v0.64.9 fixed it the same day. Growth is still an open theme:
  [#4188](https://github.com/manaflow-ai/cmux/issues/4188) (80 GB from retained
  WebKit and helper processes) and
  [#2962](https://github.com/manaflow-ai/cmux/issues/2962) (70+ GB on a 16 GB
  Mac) are open. In August a user wrote that they "loved using cmux for several
  weeks until I saw the ram usage" (Oras,
  [49206763](https://news.ycombinator.com/item?id=49206763)); its maker answered
  that his own cmux, with 136 workspaces and 218 terminals, was "hovering around
  5.7 GB", and "we definitely have more work to do" (lawrencechen,
  [49207950](https://news.ycombinator.com/item?id=49207950)).
- **Sessions lost on restart.**
  [#2823](https://github.com/manaflow-ai/cmux/issues/2823), open since
  2026-04-11 and still open:

  > "It's a big deal and the only reason I can't use cmux right now. In the
  > weekends I close work related apps, cmux included. And if my computer
  > restarts, then I loose all current tabs and workspaces." — Seluj78,
  > [#2823](https://github.com/manaflow-ai/cmux/issues/2823#issuecomment-4231347935),
  > 2026-04-12

  A September report on 0.64.25 still lost restoration "on a meaningful chunk of
  my workspaces after a restart", though its author couldn't reproduce it on a
  build from `main`, "which suggested a fix for this had already landed on main
  but hadn't made it into a release yet" (LawSnap,
  [#2823](https://github.com/manaflow-ai/cmux/issues/2823#issuecomment-5736253872)).
  A new user in December praised the opposite: "if you close your window it
  restores all open terminals including the Claude sessions running inside"
  (akkad33, [50751271](https://news.ycombinator.com/item?id=50751271)).
- **Status users don't trust.**
  [#1027](https://github.com/manaflow-ai/cmux/issues/1027), "Sidebar 'Running'
  and 'Needs Input' status indicators are flaky and unreliable", filed by a
  co-founder in March, is open with 45 reactions: "5 open PRs. Still no fixes?
  This is pushing me away from cmux, I want to like it, but this is driving me
  crazy." (felixakiragreen,
  [#1027](https://github.com/manaflow-ai/cmux/issues/1027#issuecomment-5465926609),
  2026-08-30). A design limit sits beside it: status shows per workspace, and
  one user left for herdr because "having multiple agents in the same workspace
  would sometime produce confusing results" (bloody-crow,
  [48825383](https://news.ycombinator.com/item?id=48825383)).
- **The wrapper.** On 2026-05-05 the 0.64.0 `claude` wrapper made
  bypass-permissions mode available without asking
  ([#3547](https://github.com/manaflow-ai/cmux/issues/3547)): "I just downloaded
  cmux for the first time this morning, and this feels like a critical concern
  for me. I'm going to uninstall and keep an eye out for an update that makes
  this configurable." (jrr8). It was fixed the same day
  ([#3564](https://github.com/manaflow-ai/cmux/pull/3564)). The wrapper still
  draws bugs: [#2140](https://github.com/manaflow-ai/cmux/issues/2140) (its
  hooks are undocumented),
  [#33702](https://github.com/manaflow-ai/cmux/issues/33702) ("0.65.2 `claude`
  command is intercepted by cmux and it breaks it"),
  [#74794](https://github.com/manaflow-ai/cmux/issues/74794) and
  [#79357](https://github.com/manaflow-ai/cmux/issues/79357) are open.
- **Mac-only, and bloat.** People leave for tools that run where their agents
  run, or for something smaller:

  > "Yeah I was using cmux but it was Mac only and now I run herdr on my wsl and
  > tunnel in from Mac and it’s awesome that it just mirrors everything." —
  > Johnny_Bonk, [49202533](https://news.ycombinator.com/item?id=49202533)

  > "I replaced cmux on Mac and several cmux clones on Linux with Orca. Not
  > looking back." — jimisola,
  > [#330](https://github.com/manaflow-ai/cmux/issues/330#issuecomment-6436438580),
  > 2026-10-27

  > "I have been using cmux for a year before transitioning to Rex. … I had the
  > feeling it’s starting to be a be bloated and they started pushing features
  > with their account I don’t need." — darkamaul,
  > [50378115](https://news.ycombinator.com/item?id=50378115)

  An iTerm2 user watching from outside put the same worry in a word: "cmux is
  indeed quite good but it has become a HYDRA and will keeps on growing in every
  direction." (justauserid,
  [50269107](https://news.ycombinator.com/item?id=50269107)).

Since July, users on HN name herdr, Orca, T3 Code, Corgi and Rex as where they
went. The fairest summary is a reviewer who left cmux for herdr over remote work
in June and came back to the question in August:

> "My original reason for leaving no longer applies." … "If you work locally on
> a Mac, pick cmux. If your agents run on boxes you attach to, pick herdr." —
> Matt Coles, [blog](https://coles.codes/posts/herdr-vs-cmux/), 2026-08-02

No one on HN or in cmux's tracker mentions spyc.

## Feature standing (where they differ)

| Area | cmux | spyc |
|---|---|---|
| Host | a macOS app (14+), an iOS companion; cmux TUI and NEXT's `cmux server` run on Linux | a terminal program on macOS and Linux; runs inside an SSH session as it is |
| Files | a Finder-style file explorer sidebar (tree, git status, create, rename, trash; also over SSH) and a built-in editor | a vi file commander (marks, harpoon, picks, inventory, git gutter, archives) |
| Terminal engine | libghostty | libghostty-vt |
| Agents | any CLI; hooks for Claude Code, Codex, Gemini, Cursor and others | claude, codex, agy and zot by profile; any program in a tab |
| Attention | blue ring, lit tab, macOS notification, jump to latest unread; "done" held while background work runs | per-tab dots from hooks and MCP self-report, a held `waiting`, `Space !` |
| Hooking Claude Code | a `claude` wrapper on `PATH` adds `--settings` and `--session-id` | hooks installed once in the user's configuration, after a `[Y/n]`; no wrapper on `PATH` |
| Agent control surface | CLI and socket: read and type into any pane, screenshots, the browser | MCP: the user's working set (cursor, picks, inventory), worktrees, scopes; no tool types into a pane |
| Review | branch and PR status in the sidebar, a diff viewer; in NEXT, diff comments the agent answers | in-process gix diff, show and blame in the pager; nothing sent back to the agent |
| Persistence | on the Mac, layout, scrollback and agent resume at relaunch, and running programs with opt-in `local-tmux` (through a quit, not a reboot); on an SSH host, a daemon keeps them through an app relaunch; `cmux server` claims a reboot | a jar per pane keeps each program through a crash, a closed terminal or a detach (`^d`); `:q` ends them; `spyc -r` starts them again after a reboot |
| Remote | `cmux ssh` (March): a daemon on the host, agents there, sidebar and notifications on the Mac | spyc on the host over SSH; `spyc attach` |
| Licence, accounts, telemetry | GPL-3.0-or-later app, BUSL-1.1 servers; an account for iOS and cloud; PostHog on by default | BSD-3-Clause; "No telemetry. No accounts." |

## Strategic read

**What cmux changes in this document:**

- **Its old row overstated the drama.** The 80 GB OOM in 0.64.8 and the
  wrapper's bypass flag were each one release, fixed the same day; memory growth
  from WebKit and helper processes
  ([#4188](https://github.com/manaflow-ai/cmux/issues/4188)) is still open. What
  has lasted is session loss
  ([#2823](https://github.com/manaflow-ai/cmux/issues/2823)), status users don't
  trust ([#1027](https://github.com/manaflow-ai/cmux/issues/1027)) and no Linux
  GUI ([#330](https://github.com/manaflow-ai/cmux/issues/330)), and those are
  the three things spyc's jars, dots and platform list answer.
- **Remote is not a cmux gap.** `cmux ssh` has run agents on a host behind the
  Mac UI since March, and since June a daemon there keeps them through a
  reconnect. The May quote in [§1a](herdr.md) came after it shipped, from a user it didn't
  suit. NEXT's `cmux server` keeps agents running on a Linux box, by its docs
  through a reboot. What stays spyc's is running in the terminal itself, with
  nothing to install on the machine in front of the user and no Mac required.
- **It is spyc's nearest neighbour underneath.** The same Ghostty core, the same
  attention signals (OSC, hooks, a held "done"), and the same dependency on
  Claude Code's `Stop` payload. Both tripped on that payload listing an
  artifact's live-update watch as running work (cmux
  [#14918](https://github.com/manaflow-ai/cmux/issues/14918), spyc #941,
  upstream
  [anthropics/claude-code#116625](https://github.com/anthropics/claude-code/issues/116625)).
  A change there moves both.
- **Persistence depends on where.** On the Mac, spyc's jar keeps programs
  through a crash, a closed terminal or a detach, where cmux by default restarts
  agents from saved session ids; but cmux's opt-in `local-tmux` also survives a
  quit, and spyc's `:q` ends its jars. On a remote host, cmux's daemon keeps
  programs through an app relaunch, and `cmux server` claims a reboot, which a
  jar does not survive.
- **The work has moved to NEXT.** The classic app's `main` fell from 6,642
  commits in September to 1,038 in November with no stable release since
  2026-10-27, while the NEXT branch took 29,191 in November. The direction is
  NEXT, `cmux server`, cmux TUI, cloud VMs and the iOS app.

**Where cmux beats spyc (be honest):** the polish of its attention features,
which users name as the reason they stay; a native Mac app with no terminal to
learn; the browser pane; Claude Code teammates as native splits; the iOS app; a
socket that scripts everything; remote programs that a host daemon keeps by
default; and 29k stars with a team shipping fast.

**Where spyc wins:** the whole tool on Linux and in any terminal, including over
SSH; a keyboard (vi) file commander and an in-process review loop inside the
terminal; no wrapper on the agent; an agent surface that carries the user's
working set and cannot type into another pane; no account or telemetry; and
status built on a held `waiting` and MCP self-report, where cmux's status dots
are among its longest-running complaints.

**Take, don't chase.** Its attention features already exist in spyc's own form
(dots, the held `waiting`, `Space !`). Worth taking, and small: tagging an
agent's report as turn done, needs permission or idle. Not worth chasing: the
browser, the phone app, cloud VMs, the teammate shim and the wrapper.

**Watch conditions.** Two things are on spyc's ground: cmux TUI, a Rust
multiplexer on libghostty-vt for Linux and Windows with a headless server
(latest build 2026-12-11), and NEXT's `cmux server`, which keeps agents running
on a Linux box. A GUI for Linux
([#330](https://github.com/manaflow-ai/cmux/issues/330)), a fix for session loss
([#2823](https://github.com/manaflow-ai/cmux/issues/2823)) or for the status
dots ([#1027](https://github.com/manaflow-ai/cmux/issues/1027)) would each
remove a reason users give for leaving.

## Sources

- **cmux (§1i, added 2026-12-12):** [repo](https://github.com/manaflow-ai/cmux)
  · [cmux.com](https://cmux.com) docs (SSH, iOS, session restore, API,
  configuration, TUI, NEXT, `cmux server`) and pricing · the TUI build manifest
  at files.cmux.com · the README and `docs/agent-hooks.md`,
  `docs/notifications.md`, `docs/local-tmux.md`, `daemon/remote/README.md` read
  whole · counts via the GitHub API (`repos/manaflow-ai/cmux`, contributors and
  commits page counts for `main` and `feat-cmux-next`, `search/issues`,
  `search/commits`, every page of `/releases`, `/languages`, `/license`) · the
  YC company page · issues #330, #469, #1012, #1027, #2140, #2823, #2962, #3547,
  #3749, #4188, #4529, #14918, #33702, #74794 and #79357 and PRs #1296, #1963,
  #3564, #3751, #4807, #7129, #20079 and #53688 via `gh api` — **GPL-3.0-or-later and
  BUSL-1.1; ideas only, no code reused.** HN via the Firebase item API: 48559650
  (vadepaysa), 50151465 (whyho), 50151619 (pwillia7), 49206763 (Oras), 49207950
  (lawrencechen), 50751271 (akkad33), 48825383 (bloody-crow), 49202533
  (Johnny_Bonk), 50269107 (justauserid), 50378115 (darkamaul). Blog posts: [Alex
  Dunlop](https://www.alexdunlop.com/writing/best-terminal-for-claude-code),
  [Matt Coles](https://coles.codes/posts/herdr-vs-cmux/). Reddit refused
  automated fetches and is not used.
