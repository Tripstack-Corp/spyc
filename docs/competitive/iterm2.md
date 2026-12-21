# 1j. iTerm2 — the incumbent Mac terminal, now with agent status (2026-12-20)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

[iTerm2](https://iterm2.com) is the long-standing macOS terminal, and one of the
three that [§1d](yazi.md) names as where spyc's Mac users run spyc. Its 3.7 series turned
it into an agent terminal too: a Claude Code integration, per-tab agent status,
a window that lists every session's status, and groups of sessions built around
an agent. The code is on GitHub
([gnachman/iTerm2](https://github.com/gnachman/iTerm2), issues turned off), and
the tracker is on GitLab
([gnachman/iterm2](https://gitlab.com/gnachman/iterm2)). It is **GPL v2 or
later**, "effectively GPL v3" because of Apache-2.0 dependencies, and funded by
donations (299 GitHub sponsors); there is no paid tier. On 2026-12-20 the GitHub
repo has **18,388★ and 1,602 forks** and 336 contributors, and the GitLab
tracker 12,760 issues, 3,557 of them open.

It is one person's project. George Nachman wrote 3,623 of the 3,838 commits of
2026 (94%), and the pace has risen: 195 in June, 711 in October, 574 in November
and 656 by 20 December. About 225 of this year's commit messages credit Claude
as a co-author. 3.7.0 shipped on 2026-09-08 after twelve betas from April; the
stable release is 3.7.10 (2026-12-11), and the beta 3.7.11beta1. It runs on
macOS only, and 3.7 needs macOS 13 or later.

> **Provenance.** Counts from the GitHub API on 2026-12-20
> (`repos/gnachman/iTerm2`, the contributors page count, Sponsors via GraphQL),
> GitLab's `issues_statistics` and issue search, and `git log` on a full clone
> of master at `9061d138` for authors and monthly commits. Features from
> iterm2.com's Claude Code integration, Session Status, Workgroups, utilities,
> restoration, AI chat and companion pages, and from the release notes in the
> repo (`docs/notes-*.txt`) and on the downloads page. Behaviour the docs don't
> state was read from the source at that commit and is described here in our own
> words; **GPL: ideas only, no code reused.** GitLab issue text from its public
> GraphQL API, HN items from the Firebase item API for author and timestamp, and
> blog posts fetched whole with each quoted sentence matched exactly. Reddit
> refused automated fetches, so no Reddit thread is used.

## What it is

A Mac terminal with tabs, splits, a toolbelt sidebar, profiles, triggers and a
Python API, plus three things this document cares about:

- **Agent status on every tab.** The Claude Code integration (iTerm2 › Install
  Claude Code Integration) turns on the Python API and adds hooks to the user's
  `~/.claude/settings.json` for ten events, `PreToolUse` and `PostToolUse` among
  them. Each runs `it2 handle-agent-hook` (a separate `cc-status` program until
  3.7.7). A tab shows working, waiting, done, error, idle or, since 3.7.8,
  "background": the turn is over but agents or commands it started are still
  running. Like cmux and spyc it reads the `background_tasks` list in Claude
  Code's `Stop` payload, since 3.7.0beta7 (July). Since 3.7.5 it also takes
  status through the Program Status Protocol (OSC 7501, [§1f](session-layer.md)), which Claude Code
  sends by itself from 2.1.295, so a tab follows Claude Code even without the
  hooks. Since 3.7.8 the hooks add only "background" and the last message;
  before that, the two took turns overwriting the tab's status. Codex works
  through the same hooks since 3.7.5, set up by hand.
- **Places to see it.** The Session Status tool in the toolbelt lists sessions
  by urgency and can notify on a status change. The Cockpit (⌥⇧⌘C) shows every
  window's sessions in one panel and has a composer that sends one command to
  many sessions. Alerts can go to iTerm2 Buddy, an iOS companion app (3.7.0),
  which can also watch and type into sessions.
- **Workgroups.** A set of sessions built from one: the Claude Code Workgroup
  puts a Diff peer (`git difftool` or `git diff` in a terminal) and a Code
  Review peer (a second `claude` told to post findings as "clippings") beside the
  agent's chat, entered and left by triggers on the `claude` job.

Around those:

- **Scripting.** The `it2` command (3.7.0) and the Python API can send text to
  any session and read its screen, so one agent can drive another's session.
  There is no MCP server; the 16 tools of iTerm2's own orchestration chat are
  internal to that chat.
- **AI chat**, in a separately installed plugin since 3.5.1. Turning it on
  needs an administrator, and MDM can forbid it. Providers include OpenAI,
  Anthropic, Gemini and Ollama, a first-class provider since 3.7.5.
- **Persistence.** "Session restoration works by running your jobs within
  long-lived servers rather than as child processes of iTerm2. If iTerm2 crashes
  or upgrades, the servers keep going." ⌘Q ends those jobs by default ("Quitting
  iTerm2 with Cmd-Q will terminate your jobs and they won't be restored"), and a
  reboot ends them, though "the window contents should be restored". Logging out
  ends them too: the server exits once it finds its login session gone (from the
  source; the docs don't say). Since 3.7.10, after a reboot a restored session
  offers to resume the Claude Code or Codex conversation it was running, one at
  a time or all at once: the agent starts again with its conversation, rather
  than being kept.
- **Remote.** tmux integration (`tmux -CC`) keeps sessions on a tmux server
  through a disconnect, and SSH Integration installs the Claude Code hook on a
  host when the installer is opened from a session there. Status works in tmux
  integration panes and over SSH Integration, but not in a plain tmux session or
  Zellij: "Session Status is tied to an iTerm2 session, and Zellij runs all of
  its tabs and panes inside one iTerm2 session" (the maintainer on
  [#13201](https://gitlab.com/gnachman/iterm2/-/issues/13201)).
- **No file manager and no worktrees.** There is no file browser, no worktree
  feature and no diff renderer of its own; diffs are `git` running in a peer.
- **Data.** No telemetry turned up in a search of the source, and no privacy
  policy page was found, so that is an inference, not a promise.

The adoption signal is thin. The 3.7.0 release drew 13 points on Hacker News,
and posts about the integration three each. No install counts are published.

## What users actually say (verified)

Praise is for the status and the hooks:

> "The new Session Status functionality is incredibly useful when working with
> multiple AI coding agents in iTerm2. However, notifications are redundant when
> the session that generates them already has keyboard focus." — cleg,
> [GitLab #13280](https://gitlab.com/gnachman/iterm2/-/issues/13280), 2026-12-08

> "This is why I use Terminal as my primary terminal, and iTerm as my AI
> terminal. iTerm gets no permissions, I move specific things to Terminal to do
> it. … And iTerm has better harness hooks anyway." — jshier,
> [49939855](https://news.ycombinator.com/item?id=49939855), 2026-10-02

> "This directly addresses the problem I had been trying to solve with
> SessionCue." — kyungseo,
> [blog](https://kyungseo.github.io/en/posts/sessioncue-iterm2-integration/),
> 2026-09-11, on keeping their own attention app on hold after trying Session
> Status; the same post says the integration "does not fully cover SessionCue's goal of
> handling Claude Code and Codex together"

Users take the tab dot and skip the rest, and some want more than the dot:

> "Since the latest update appeared to (mostly correctly) infer claude code
> status automatically, this was enough to nudge me into actually installing the
> integration (specifically the tab indicator part of it, the workgroups stuff
> doesn't appeal to my way of working at the moment)" — Glen Mailer,
> [iterm2-discuss](https://groups.google.com/g/iterm2-discuss/c/GTtAjNve1MI),
> 2026-10-19

> "I usually have 10+ Claude Code sessions open across several projects: some
> working, some waiting for me, some parked for later. Tab titles and status dots
> stopped being enough, so I built a Toolbelt panel on top of the Python API and a
> Claude Code hook." — gray_gt,
> [GitLab #13215](https://gitlab.com/gnachman/iterm2/-/issues/13215), 2026-11-16

A restart loses the agents, which is what spyc's jars are for:

> "I usually have 10+ Claude sessions open across projects, so after every
> restart I have to work out which conversation was in which tab and run `claude
> --resume <id>` in each one by hand." — volodiazavalskyi,
> [GitLab #13171](https://gitlab.com/gnachman/iterm2/-/issues/13171), 2026-10-23,
> the issue 3.7.10's resume offer answers

The status has the same troubles as everyone's ([§3](../COMPETITIVE_REVIEW.md#3-unmet-needs--roadmap-ranked), need 2):

> "When a Claude Code turn ends with background tasks still running (background
> Bash shells or agents), the tab shows "done" for about a minute, then goes back
> to "working"." — johanneswuerbach,
> [GitLab #13144](https://gitlab.com/gnachman/iterm2/-/issues/13144), 2026-10-15,
> still open

> "The Session Status sidebar shows a single entry, and whichever agent fired a
> hook last overwrites the title, status and detail." — la-bobtheko,
> [GitLab #13201](https://gitlab.com/gnachman/iterm2/-/issues/13201), 2026-11-07,
> on agents inside Zellij

The hooks run on every tool call, and that has a cost:

> "The underlying leak is most likely a macOS bug, but iTerm2's default
> integration triggers it at a rate that makes it fatal in normal use." —
> casar68, [GitLab #13262](https://gitlab.com/gnachman/iterm2/-/issues/13262),
> 2026-12-01, on the hooks exhausting WindowServer's Mach ports and ending the
> login session; still open

Related reports: hooks that time out under load
([#13183](https://gitlab.com/gnachman/iterm2/-/issues/13183), reopened; some
causes fixed, high CPU with many busy sessions still open). The hooks live in
`~/.claude/settings.json`, so they run in every terminal: Claude Code froze
while signing in over plain SSH, outside iTerm2, with an error from the hook
([#13159](https://gitlab.com/gnachman/iterm2/-/issues/13159), open, cause
unknown). And the first keypress is lost while a `claude` process runs
([#13234](https://gitlab.com/gnachman/iterm2/-/issues/13234), open; turning off
iTerm2's `claude` watcher stops it, and the cause is not yet confirmed).

Its strengths are depth and tmux:

> "That actually touches on a killer feature of iterm that I have yet to see
> elsewhere. If you start or resume a tmux session with the -CC arg, it
> integrates with iterm2 gui natively" — paradox460,
> [50408716](https://news.ycombinator.com/item?id=50408716), 2026-11-07

> "But you would pick Ghostty over say... iTerm2 for performance (but you may
> pick iTerm2 for features, its extremely feature rich!)." — mitchellh,
> [48448945](https://news.ycombinator.com/item?id=48448945), 2026-06-08

> "I'm back on iTerm2 now cause Warp isn't approved for use at my job (and never
> would be with all their AI pushing)" — hbn,
> [49173439](https://news.ycombinator.com/item?id=49173439), 2026-08-04

Its weaknesses are speed at scale and a sense of bloat, with the AI features
named:

> "But I switched due some iTerm2 bugs and performance reasons (I'm usually
> running up to ~100 terminal panes, split across 4-5 windows and up to 9 tabs per
> window)" — ritzaco, [50271299](https://news.ycombinator.com/item?id=50271299),
> 2026-10-28

> "iTerm started pushing a ton of updates to add features that absolutely no one
> wanted. AI chat in the terminal emulator (not within the terminal), integrated
> web browser, etc." — rafram,
> [50404503](https://news.ycombinator.com/item?id=50404503), 2026-11-07

> "I quit using iTerm 2 because of the AI features. Ew." — toxik,
> [50270286](https://news.ycombinator.com/item?id=50270286), 2026-10-28

And the agent tools are taking its users:

> "Used to love iTerm but Cmux was perfect for tons of ClaudeCode/Codex
> instances." — altuzar,
> [48421067](https://news.ycombinator.com/item?id=48421067), 2026-06-06

> "A lot of new Terminals are coming out lately.. and most are just iTerm and
> it's TMUXX support but they just setup TMUXX for you (but because its not TMUXX
> you have to use their terminal), and they have AI awareness.." — rootedbox,
> [50750395](https://news.ycombinator.com/item?id=50750395), 2026-12-03

No 2026 voice names spyc.

## Feature standing (where they differ)

| Area | iTerm2 | spyc |
|---|---|---|
| Host | a macOS app (13+), an iOS companion | a terminal program on macOS and Linux; runs inside iTerm2, or any terminal, and over SSH |
| Files | none: no file browser, no worktrees | a vi file commander (marks, harpoon, picks, inventory, git gutter, archives) and worktrees through MCP |
| Agents | Claude Code by installer; Codex by hand; any program in a tab | claude, codex, agy and zot by profile; any program in a tab |
| Attention | status on each tab, the Session Status tool, the Cockpit, notifications, phone alerts; a "background" status | per-tab dots from hooks, OSC 7501 and MCP self-report, a held `waiting`, `Space !` |
| Hooking Claude Code | hooks in `~/.claude/settings.json` on ten events, `PreToolUse` and `PostToolUse` on every tool call | hooks in the same file after a `[Y/n]`, on six events; `PreToolUse` only for `AskUserQuestion` and `ExitPlanMode` |
| Agent control surface | `it2` and the Python API: send text to and read any session; no MCP | MCP: the user's working set (cursor, picks, inventory), worktrees, scopes; no tool types into a pane |
| Review | a Diff peer running `git difftool`, and a Code Review peer, a second Claude posting clippings | in-process gix diff, show and blame in the pager |
| Persistence | long-lived servers keep jobs through a crash or an upgrade; ⌘Q ends them by default; after a reboot, an offer to resume each agent's conversation | a jar per pane keeps each program through a crash, a closed terminal or a detach (`^d`); `:q` ends them; `spyc -r` starts them again after a reboot |
| Remote | tmux integration and SSH Integration; agent status there, not in plain tmux or Zellij | spyc on the host over SSH; `spyc attach` |
| Licence, accounts, telemetry | GPL v2 or later; no account; AI in an opt-in plugin; no telemetry found | BSD-3-Clause; "No telemetry. No accounts." |

## Strategic read

**What iTerm2 changes in this document:**

- **The host became a competitor.** spyc's Mac users run it in iTerm2, among
  others, and since September iTerm2 shows agent status on its own tabs. For a
  user with a few agents in a few tabs, that may be enough, and the kyungseo
  post shows a built-in feature giving a developer less reason to build a
  separate attention tool. spyc's case to that user is everything around the
  status: files, worktrees, review, persistence and Linux.
- **The two integrations meet in one settings file.** Both write hooks into
  `~/.claude/settings.json`, so with both installed every agent in spyc's tabs
  runs iTerm2's hook too. That hook finds its iTerm2 session from
  `TERM_SESSION_ID` and stays quiet only inside Zellij or a plain tmux; spyc
  passes its environment to every tab, jars included. So all of spyc's agents
  report to the one iTerm2 session spyc runs in, and its tab shows whichever
  reported last, as with Zellij in
  [#13201](https://gitlab.com/gnachman/iterm2/-/issues/13201). The hook also
  records each conversation against that session, so after a reboot iTerm2 may
  offer to resume, in the shell spyc ran from, whichever spyc agent started its
  conversation last, and `spyc -r` may resume the same conversation. After a
  `^d` and a `spyc attach` from another tab, spyc's agents, old and new, keep
  reporting to the first iTerm2 tab. This is read from both sources and not
  tested; it is worth testing, and worth a line in spyc's docs once confirmed.
- **Its hooks run on every tool call; spyc's don't.** iTerm2 hooks `PreToolUse`
  and `PostToolUse` for every tool, and #13262 and #13183 are the bill. spyc
  hooks `PreToolUse` only for the two tools that wait on the user, and has no
  `PostToolUse` hook. Keep it that way.
- **Its persistence is close to a jar, with a different default.** iTerm2's
  long-lived servers keep programs through a crash or an upgrade, as a jar does.
  It ends them on ⌘Q, where spyc's jars survive a closed terminal and a detach
  (but not `:q`). After a reboot both start agents again: iTerm2 offers to
  resume each conversation, and `spyc -r` restores the tabs.
- **It shares the `Stop` payload problem.** iTerm2 reads `background_tasks` as
  cmux and spyc do, and a comment on
  [anthropics/claude-code#116625](https://github.com/anthropics/claude-code/issues/116625)
  (2026-12-20) reports its idle tabs showing "background" because of an
  artifact's live-update watch, the bug spyc works around in #941.

**Where iTerm2 beats spyc (be honest):** it is already installed and trusted,
including at companies that won't approve AI-first terminals; its agent status
needs no new tool; the Cockpit and phone alerts; tmux integration, which users
call unique; years of terminal features; and a maintainer who often fixes
reported bugs within days.

**Where spyc wins:** Linux and any terminal, including over SSH without tmux; a
keyboard file commander, worktrees and an in-process review loop; status per
agent wherever the agents run, with no hook on ordinary tool calls; an agent
surface that carries the user's working set and cannot type into another pane;
and persistence through a closed terminal and a detach.

**Take, don't chase.** Worth taking, and small: holding back a notification
when the session it comes from has focus (cleg's request on #13280), and
"resume all" as words for what `spyc -r` does. Not worth chasing: the
Workgroup peers, the Cockpit composer, the phone app and the AI chat.

**Watch conditions.** Status per pane inside a multiplexer, which would also
cover spyc's tabs; an MCP server; ⌘Q keeping jobs by default; and a Codex
installer. A Linux build is not expected: iTerm2 is an AppKit app.

## Sources

- **iTerm2 (§1j, added 2026-12-20):** [repo](https://github.com/gnachman/iTerm2)
  and [tracker](https://gitlab.com/gnachman/iterm2) · iterm2.com's Claude Code
  integration, Session Status, Workgroups, utilities, restoration, AI chat,
  companion and downloads pages · the release notes in `docs/notes-*.txt` and
  `COPYING` at `9061d138` · counts via the GitHub API
  (`repos/gnachman/iTerm2`, contributors page count, Sponsors via GraphQL),
  GitLab's `issues_statistics` and issue search, and `git log` on a full clone ·
  GitLab issues #13144, #13159, #13171, #13183, #13201, #13215, #13234, #13262
  and #13280 via GitLab's GraphQL API — **GPL v2 or later; ideas only, no code
  reused.** HN via the Firebase item API: 49939855 (jshier), 50408716
  (paradox460), 48448945 (mitchellh), 49173439 (hbn), 50271299 (ritzaco),
  50404503 (rafram), 50270286 (toxik), 48421067 (altuzar), 50750395 (rootedbox),
  and 49625694 for the 3.7.0 post's points. Blog post:
  [kyungseo](https://kyungseo.github.io/en/posts/sessioncue-iterm2-integration/).
  [iterm2-discuss](https://groups.google.com/g/iterm2-discuss/c/GTtAjNve1MI)
  (Glen Mailer). Reddit refused automated fetches and is not used.
