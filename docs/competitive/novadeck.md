# 1k. novadeck — the inbox that answers for you (2026-12-21)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

[novadeck](https://github.com/novadeck-org/novadeck) ([novadeck.dev](https://novadeck.dev))
is "Run a bunch of coding agents at once, and actually keep up with them": an
Electron app for macOS, Windows and Linux, plus a headless Linux server. It is
**GPL-3.0-or-later**, with a CLA for contributions, and one person's work: on
2026-12-21 it has **104★**, 6 forks, and 1,486 of its 1,520 commits from its
author (the rest from Dependabot and one contributor), in three months
(created 2026-09-19). It ships several releases a day (v1.27.16 on
2026-12-21). It came up in the r/Jetbrains thread of [§1h](orca.md)'s update, as an example
of a tool an agent reaches over a CLI or MCP.

> **Provenance.** Counts from the GitHub API on 2026-12-21
> (`repos/novadeck-org/novadeck`, contributors, releases, languages). The README
> and `dev-docs/agent-messaging.md`, `agent-workspace.md`,
> `harness-coverage.md` and `server.md` read, and the Claude Code adapter's
> `harnesses/claude/src/dialogs.ts` and `startup.ts` read for how it answers
> and signs in. **GPL: ideas only, no code reused.** It is too new for user
> voices: none were looked for, and the section rests on the project's own text
> and code.

## What it is

- **Real terminals, its own plugin.** It runs Claude Code, Codex, Antigravity,
  OpenCode and Pi "on your own accounts": the interactive TUI in a pty, with a
  plugin it installs (hooks, and an MCP server agents call). Each terminal says
  working, asking, failed or done, in Focus, Canvas or Grid views. Nothing in
  its dependencies is the Agent SDK, but its usage display starts
  `claude -p` in stream-json mode on the user's login, with no prompt, to ask
  for the plan's limits, every few minutes while a session reports limits
  (`harnesses/claude/src/usage.ts`).
- **An Inbox that answers.** "Permission prompts, plans, questions. They all
  land in the Inbox. I answer from there, usually in one click". It reads the
  dialog from the agent's screen, checks it against what the hook said the
  request asks (the command, the file, the options), and types the answer's
  keys; anything it can't match "reads as undefined".
- **Agents that message each other.** By handle, across harnesses and projects
  on one machine, and a lead agent can start teammates and answer their
  questions. Its design rules: "Agents never speak as the person": another
  agent's text reaches a model only through a hook, wrapped and attributed, and
  the only thing its messaging types is a constant "doorbell" line, after it has
  seen the screen is quiet.
- **A worktree per agent**, with a Worktrees panel showing each one's pull
  request, checks and agent, cleaned up after the merge.
- **A live Files tree**: "all their changes in one tree, live, each file marked
  with who's on it. Two of them going for the same file? I know before git
  does."
- **A companion pane** beside each terminal for what the agent made: a page, a
  diff, an image, a video, a PDF, a 3D model, a CSV or a folder.
- **Machines.** Phones and browsers pair by QR code through its relay, end to
  end encrypted, or directly; a headless Linux server keeps agents running with
  the laptop shut. "Free and open source, no sign-up", and "no account, no
  telemetry".

## Strategic read

**What it shows.** novadeck is the attention board ([§3](../COMPETITIVE_REVIEW.md#3-unmet-needs--roadmap-ranked), need 2) taken one step
further: it doesn't only say who needs you, it answers for you from one place,
as tuios's Inbox does in a terminal ([§1g](tuios.md)). Its terminals stay within
Anthropic's rules as [§1h](orca.md)'s update reads them: the unmodified CLI, signed in by
the user, with hooks and MCP. Its usage display does not: a headless
`claude -p` on the user's login is the kind of run [§1h](orca.md) says spyc should not
make. In shape it is
spyc's closest GUI relative after cmux, and like Orca it is an Electron app.

**Where it beats spyc:** answering prompts without going to the tab; agents
that message each other, with a careful design for it; the live Files tree with
who is writing what; the companion pane; and phones and a server.

**Where spyc wins:** a terminal program that runs anywhere, including over SSH;
a keyboard file commander and in-process git review; one native binary against
an Electron app; jars that keep programs through a crash, a closed terminal or
a detach; no tool that types into a pane; and no headless run on the user's
login.

**Take, don't chase.** Worth taking:
- **Answering from the board** (not filed; it would build on #2424's board and
  #2425's reasons): a permission, a plan or a
  question answered from the list, which spyc would do as the user's own input,
  with novadeck's rule that what is typed must match what the hook said is
  asked.
- **Who is on this file**: spyc's file view could mark a file an agent has
  claimed (`register_scope`) or is changing, and flag two agents on one file
  before they collide.
- **novadeck's messaging rules**, if spyc ever lets agents talk: never as the
  person, through a hook, attributed, with nothing typed but a fixed line.

Not worth chasing: the Canvas, the 3D and video viewers, phone pairing and the
relay.

**Watch conditions.** A terminal client, or users: at 104★ it has neither a
community nor a second maintainer yet.

## Sources

- **novadeck (§1k, added 2026-12-21):** [repo](https://github.com/novadeck-org/novadeck)
  · its README, `dev-docs/agent-messaging.md`, `agent-workspace.md`,
  `harness-coverage.md` and `server.md`, and `harnesses/claude/src/dialogs.ts`,
  `startup.ts` and `usage.ts` · counts via the GitHub API
  (`repos/novadeck-org/novadeck`, contributors, releases, languages) —
  **GPL-3.0-or-later; ideas only, no code reused.**
