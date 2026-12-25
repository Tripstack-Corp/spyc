# Competitive review & go-to-market — AI coding-agent managers (+ the file-manager lane)

Competitive analysis of the AI coding-agent orchestration tools spyc shares a
category with, plus a go-to-market plan — grounded in **verified user voices**,
not vendor marketing. Every quote here and on its pages was fetched from its
source and checked for verbatim text and correct attribution. spyc straddles
two lanes — the
agent-manager category (§1, [§1a](competitive/herdr.md)–[§1c](competitive/claude-code-ide-el.md)) and the TUI **file-commander** lane, whose
incumbent Yazi is covered in [§1d](competitive/yazi.md) (folded in 2026-07-01 from the standalone Yazi
review; the raw original is archived at `docs/archive/YAZI_COMPETITIVE_REVIEW.md`)
and whose minimalist counterweight lf is covered in [§1e](competitive/lf.md). [§1f](competitive/session-layer.md) records a third
thing — the **session layer** beneath both lanes (Superlogical, zmx), added
2026-09-04 on a stated-facts basis rather than the mine-and-verify standard, and
brought to that standard on 2026-11-03.
[§1g](competitive/tuios.md) covers tuios, a Go multiplexer that grew an agent inbox, added 2026-11-03.
[§1h](competitive/orca.md) covers Orca, the Electron "agent IDE" that is now the largest tool in the
category, added 2026-11-23. [§1i](competitive/cmux.md) covers cmux, the macOS terminal whose attention
features set the bar, added 2026-12-12. [§1j](competitive/iterm2.md) covers iTerm2, the incumbent Mac
terminal, which added agent status in 2026, added 2026-12-20. [§1k](competitive/novadeck.md) covers
novadeck, an Electron app whose inbox answers agents' prompts, added 2026-12-21.
[§1l](competitive/t3code.md) covers T3 Code, one app over every agent, added 2026-12-24.
Each tool's section is its own page under `docs/competitive/`, kept under its
section number; this page keeps the landscape, the synthesis and the plan.

> **Method.** Two deep-research passes. The first (v1) drew only on vendor
> primary sources (GitHub READMEs, changelogs, marketing pages) and produced a
> conclusion that turned out to be wrong (see the correction below). This
> document is the second pass (v2): a targeted mine of real user sentiment —
> Hacker News comment threads, GitHub issues, Reddit, X — with an adversarial
> verification step that **fetched each source to confirm the quote and its
> attribution**. 78 evidence items were mined → **71 verified real, 6 killed as
> misattributed** (real quote, wrong author), 1 partial. Star/version counts are
> mid-June 2026 and drift; this space moves weekly.
>
> **Third pass (2026-08-12)** added [§1e](competitive/lf.md) (lf) on the same standard: repo counts,
> releases, contributors and per-author commit history from the GitHub API; the
> feature surface read from lf's own `doc.md`/`CHANGELOG.md` at master rather than
> a summary; and **every quote re-fetched from HN's Firebase item API** for author
> and timestamp, because a search-engine snippet is not attribution. Two stale
> spyc-side rows in [§1d](competitive/yazi.md) were corrected in the same pass (mouse support, Yazi's
> star count).
>
> **Fourth pass (2026-11-03)** added [§1g](competitive/tuios.md) (tuios) on the same standard, and
> corrected the claims it made stale: needs 2 and 3 in §3, the first two moves
> in §6, and herdr's star count in §1. The same pass appended dated updates to
> [§1a](competitive/herdr.md) (herdr's relicence, funding and desktop app) and [§1f](competitive/session-layer.md) (Rex's beta and OSC
> 7501), bringing [§1f](competitive/session-layer.md) to the mine-and-verify standard.
>
> **Fifth pass (2026-11-12)** recorded spyc's own change of answer: 3.0's
> durable sessions are a jar per pane (ROADMAP's decisions log, 2026-11-12),
> so "not a daemon" in [§1a](competitive/herdr.md), §3 and §6 is corrected, with a dated update in [§1a](competitive/herdr.md).
>
> **Sixth pass (2026-11-23)** added [§1h](competitive/orca.md) (Orca) on the same standard, updated
> Conductor's row in §1 (it is joining Meta), noted in §1 and §4 that the GUI lane
> is no longer macOS-only, and added a section to §4 on whether spyc should call
> itself an "agent IDE".
>
> **Seventh pass (2026-12-12)** added [§1i](competitive/cmux.md) (cmux) on the same standard and
> rewrote cmux's row in §1, whose 80 GB OOM and wrapper claims were each one
> release, fixed the same day (80 GB growth from WebKit, #4188, is still open).
> It corrected four cmux citations: cmux #3751 is a pull request that was closed
> unmerged, not a change cmux made; the #2823 quote in §3 joined two authors and
> is split; and two quotes gained words or punctuation their sources have
> (lawrencechen's comma, BartInTheField's "with it").
>
> **Eighth pass (2026-12-20)** added [§1j](competitive/iterm2.md) (iTerm2) on the same standard, and a
> row for it in §1.
>
> **Ninth pass (2026-12-21)** added dated updates to [§1f](competitive/session-layer.md) (a Rex user's agent
> board, and raptorpack) and [§1h](competitive/orca.md) (Orca's chat view and Anthropic's login rules),
> a boards update to §3's need 2 listing #2424 to #2429, and an objection to §4.
> It also added [§1k](competitive/novadeck.md) (novadeck) and a row for it in §1, on the project's own
> text and code, without user voices. Reddit refuses automated fetches, so its
> quotes were copied from the pages by the owner on 2026-12-21; the r/Jetbrains
> thread's link was not found.
>
> **Tenth pass (2026-12-21)** moved each tool's section to its own page under
> `docs/competitive/`, with its sources.
>
> **Eleventh pass (2026-12-23)** added a dated update to [§1f](competitive/session-layer.md): Rex is public and free,
> and its preview file viewer is compared with spyc's pager. Rex was not run.
>
> **Twelfth pass (2026-12-24)** added [§1l](competitive/t3code.md) (T3 Code) on the same standard, read
> but not run, with a list of how spyc would meet the same needs its own way.

---

## Correction to the first pass

> ~~"The TUI-native agent-orchestration space is almost empty — a blue ocean."~~

**It isn't.** The terminal lane already has **two** incumbents — **Claude Squad**
(7.9k★, Go, the self-described "most popular claude code multiplexer") and, as of
2026, **herdr** (~7.4k★, **Rust**, "agent multiplexer that lives in your
terminal") — plus agent-deck, crmux, Codirigent, AgentWire and others. Users
track **8+ tools by name** and are visibly fatigued by the flood. spyc's opening
is real, but it is **differentiation in a crowd**, not first-mover in a vacuum.

herdr matters more than the rest because it is spyc's **Rust-TUI twin**: same
language, same cross-platform lane, and it has *already shipped* the two things
this review flagged as spyc's biggest openings — a live agent-status sidebar
(unmet need #2) and, architecturally, session persistence via a detach/reattach
daemon (unmet need #4). It is fresh, sharp proof that **"a cross-platform Rust
TUI" cannot itself be spyc's differentiator.**

The differentiator therefore has to be **what spyc is that herdr and Claude Squad
are not** — and the deep dive in [§1a](competitive/herdr.md) confirmed (June 2026) herdr had *none* of these: a real
vi-driven **file manager** you already live in (navigation, git-status gutter,
marks, harpoon, picks), an **in-process diff/review loop** (herdr's own marketing
concedes worktree-diff-review to others), and the **MCP bridge** that grounds the
agent in your view. The wedge is **file-manager + review + MCP**, not "terminal,
cross-platform, Rust" — herdr owns that ground too.

---

## 1. The landscape

Two lanes. The **GUI/macOS lane** is busy and well-funded but structurally
locked to one OS and paying for it in stability. (**2026-11-23:** no longer
so: Orca, the largest tool in this table, ships on macOS, Windows and Linux. See
[§1h](competitive/orca.md).) The **terminal/cross-platform
lane** is where spyc lives — and it already has occupants.

| Tool | Lane | What it is · signal |
|------|------|---------------------|
| **Claude Squad** | TUI · cross-plat | 7.9k★ · Go · tmux+worktrees, AGPL. The terminal incumbent; "works like you'd expect," but dinged for clunky UX and no uninstall script. |
| **herdr** | TUI · cross-plat | ~47.8k★ (2026-11-03; ~7.4k in June) · **Rust** · Apache-2.0 (AGPL until July) · YC F26, $6M seed. The closest twin — live agent-status sidebar (blocked/working/done/idle), detach/reattach daemon + live binary handoff, a Unix-socket orchestration API with **wait/subscribe** verbs, 15+ agents. But **no MCP**, and its terminal UI has **no file manager or diff/review** (its desktop app, 2026-10-16, adds both) — and its two headline features (hook-free status detection, persistence) are exactly where its bug reports cluster. See [§1a](competitive/herdr.md). |
| **tuios** | TUI · cross-plat | 6.3k★ · **Go** · MIT, one maintainer behind ~90% of commits, ~1M lines in 14 months. A client/daemon window manager with an agent **Inbox** that answers approvals, review with notes sent back to the agent, fan-out and checkpoints, plus a browser client and phone pairing; it answers herdr's socket API. No file manager. See [§1g](competitive/tuios.md). |
| **Orca** | GUI · **cross-plat** + phones | **134k★** (2026-11-23) · Electron/TypeScript · MIT · Stably AI, YC. Calls itself "the agent IDE" and is the largest tool here: agents as a CLI or a chat, worktrees, review notes sent back to the agent, a coordinator that starts workers, SSH hosts and cloud VMs behind a local UI, a phone app, and bots asked from Slack. Users praise remote and mobile; the tracker shows the weight of an Electron app (multi-GB memory, freezes) and an `orca` CLI that lets any agent type into any terminal. No file manager, no vim mode. See [§1h](competitive/orca.md). |
| **T3 Code** | GUI · **cross-plat** + web + phones | **110k★** (2026-12-24) · Electron/TypeScript · MIT · T3 Tools. One interface over nine agents and any ACP one, so it owns the conversation: search, rewind, a change of agent mid-thread, delegation. Users praise the phone app and sidebar; telemetry on by default cost it trust. No file manager. See [§1l](competitive/t3code.md). |
| **cmux** | GUI · macOS | **29k★** (2026-12-12) · Swift/libghostty · GPL-3.0 app, BUSL server parts · Manaflow, YC. Users love its notification rings and vertical tabs. The 80 GB OOM of 0.64.8 and the wrapper that enabled bypass mode were each fixed the same day (WebKit memory growth is still open); what lasts is lost sessions on restart, status dots users don't trust, and no Linux GUI (its most-reacted issue). `cmux ssh` (March) runs agents on a host behind the Mac UI. Work has moved to cmux NEXT, whose `cmux server`, like the separate cmux TUI, runs on Linux. A file explorer and a diff viewer, but no keyboard file commander. See [§1i](competitive/cmux.md). |
| **iTerm2** | GUI · macOS | **18.4k★** (2026-12-20) · Objective-C/Swift · GPL v2 or later · one maintainer (94% of 2026's commits), donations. The incumbent Mac terminal, and one that spyc's Mac users run spyc in. 3.7 (September) added agent status on each tab from Claude Code hooks, the Cockpit and Workgroups with Diff and Code Review peers; point releases added OSC 7501 (3.7.5), a "background" status (3.7.8) and an offer to resume each agent's conversation after a reboot (3.7.10). Its hooks run on every tool call, and the tracker shows the cost (WindowServer exhaustion, timeouts). No file manager or worktrees; no MCP. See [§1j](competitive/iterm2.md). |
| **novadeck** | GUI · **cross-plat** + server | **104★** (2026-12-21) · Electron/TypeScript · GPL-3.0-or-later · one author (1,486 of 1,520 commits), three months old, several releases a day. Agent CLIs in real terminals with its own plugin (hooks and MCP); an **Inbox** that answers permission prompts, plans and questions from one place; agents that message each other by handle; a worktree per agent with its PR and checks; a live Files tree marking which agent is writing each file. A headless Linux server and phone pairing. No account, no telemetry. See [§1k](competitive/novadeck.md). |
| **supacode** | GUI · macOS 26 | Worktree command-center; beta, single-maintainer (~1,574 commits by one person), "Other" license, macOS-26-only floor, ~1k Homebrew installs/qtr. |
| **Conductor** | GUI · macOS | Cloud/GitHub-OAuth model triggered a trust backlash ("keys for the kingdom"); "silicon only." Announced it is joining Meta (2026-11-04); its announcement now says it will still be developed. Users moving off it name Orca ([§1h](competitive/orca.md)). |
| **Superset** | GUI · macOS | "Run 10 parallel agents"; surfaced the review-bottleneck and DB-isolation debates. |
| **agent-deck** | TUI · cross-plat | 338★ · Go · MIT. Feature-maximalist: MCP socket pooling (claims 85–90% memory reduction), status-transition notifications, cost dashboard, "conductor" agents. |
| **psmux** | TUI · **Windows** | Rust · "the native Windows tmux" (ConPTY, reads `.tmux.conf`, 83 tmux commands). A **multiplexer**, not a manager — its one agent feature renders Claude Code teammate agents into panes. No file manager, MCP, git, or context-sharing. Different lane (Windows) + different layer. See [§1b](competitive/psmux.md). |
| **claude-code-ide.el** | editor plugin | 1.6k★ · 109 forks · Emacs. The closest **architectural** twin outside the TUI-manager space: Claude Code runs in a hosted terminal pane (vterm/eat/ghostty) behind a **bidirectional MCP bridge** that pushes live editor context (file, selection, diagnostics, project) to Claude automatically. Different host (a 40-year-old editor, not a file commander) and different center of gravity — the buffer/editor is the noun, dired is a visited mode, not the driving UI. See [§1c](competitive/claude-code-ide-el.md). |
| **Yazi** | TUI · cross-plat · **file manager** | ~41.3k★ (2026-08-12) · Rust · the gold-standard TUI file commander (image preview, plugins + package manager, async scheduler). A *different lane* — no agent concept, no MCP; it sets the bar for the file-manager half of spyc's identity, not the agent half. See [§1d](competitive/yazi.md). |
| **lf** | TUI · cross-plat · **file manager** | 9.5k★ · Go · MIT · ranger-inspired minimalist, now **community-maintained** (founder's last commit 2024-03-31). Ships the lane's only external **read+write** control surface (`lf -remote send`/`query`) — yet zero agent framing, and its README *Non-Features* (no tabs, no builtin pager/editor, no builtin file ops) are the precise inverse of spyc's integration bet. See [§1e](competitive/lf.md). |
| **Superlogical** | session layer | Launched 2026-07-29 · Hashimoto, Pearkes, Monk, Simpson · Notable Capital + Amplify Partners. Server-side terminal multiplexer on MIT libghostty — "the multiplexer for all work." Its terminal, **Rex**, has been **public since 2026-12-03** (beta from 2026-10-05): free, closed source, native clients plus servers, with a file browser and viewer in preview. It authored **OSC 7501**, the status escape Claude Code and Codex now emit. Mostly a *layer beneath* spyc, now growing a file browser of its own. See [§1f](competitive/session-layer.md). |
| **zmx** | session layer | Zig · the unbundled form of tmux persistence: daemon per session over a unix socket, passthrough to the PTY, libghostty-vt as a shadow state machine for rehydrating a client on reattach. Deliberately **no windows, tabs or splits**. See [§1f](competitive/session-layer.md). |
| **long tail** | mixed | Chorus · Vibetunnel · VibeKanban · Mux · Happy · AutoClaude · Codirigent · Centurion · AgentWire · Baton … |
| **spyc** | TUI · cross-plat | Rust/ratatui · in-process gix worktrees · MCP bridge · vi-keyboard **file+process+agent manager** (not just a multiplexer). |

The crowdedness is itself a documented user complaint:

> "I've been following this space and a lot of good apps: Conductor / Chorus /
> Vibetunnel / VibeKanban / Mux / Happy / AutoClaude / ClaudeSquad. All of these
> allow you to work on multiple terminals at once. Some support work trees and
> others don't. Some work on your phone and others are desktop only."
> — theturtletalks, [HN](https://news.ycombinator.com/item?id=46424501)

> "with so many open source agent managers cropping up … What's the top 5 (or
> any N) that come to mind: A) GUI based B) terminal based C) web based? Like,
> not just personal projects but something with a bit of a community around it?"
> — KronisLV, [HN](https://news.ycombinator.com/item?id=47602407)

> "hey, co-creator of Claude Squad – imo the most popular+used of these 'claude
> code multiplexers' and it's also open source and free :) works like you'd
> expect" — moofeez, [HN](https://news.ycombinator.com/item?id=44630194)

**Takeaway:** mindshare is now a moat. spyc needs a sharp one-line wedge or it
disappears into this list.

---

## 2. What users love — validated

These features are actively praised and are now table stakes; spyc should match
or beat each.

- **Vertical / list-oriented tabs.** "Vertical tabs for a terminal emulator
  seems killer, I'll be trying this out for sure." — mikkupikku,
  [HN](https://news.ycombinator.com/item?id=47086714). *Many-pane work needs a
  list layout, not a horizontal tab strip — spyc's list-driven model is the
  right shape.*
- **Instant worktree creation.** "Since there's very little friction to spinning
  up a worktree (~2s), I open one for any small tasks." — hoakiet98,
  [HN](https://news.ycombinator.com/item?id=46368739). *Sub-2s creation changes
  behaviour; keep spyc's in-process gix create instant.*
- **Programmability / scriptability.** "Love the ideas here, specifically: the
  programmability … I haven't tried it yet, but had been considering learning
  tmux partly for this." — johnthedebs,
  [HN](https://news.ycombinator.com/item?id=47083596). *spyc's MCP socket + CLI
  control surface is exactly this.*
- **"Does one thing really well."** "All I wanted was a simple way to run a bunch
  of Claude codes in parallel. This feels like just a nice clean simple
  extension of how Claude code already works." — SOLAR_FIELDS / simonbw,
  [HN](https://news.ycombinator.com/item?id=44594584). *Stay a primitive; don't
  become a workflow engine.*

---

## 3. Unmet needs → roadmap, ranked

Ranked by **demand × how well spyc is already positioned to win it**. Each item
carries a verified quote.

### 1. Worktree bootstrap — bring the untracked files *(demand: highest · effort: medium)*

The single most recurring gripe in the category: a new worktree doesn't carry
`.env`, `node_modules`, or other untracked/ignored deps, so every worktree needs
manual setup before an agent can even run tests. Stateful deps (DBs, ports,
services) are unsolved across every tool. spyc's `clean_worktree`/graveyard
machinery is the starting point.

> "…they don't include things that are not tracked by git — e.g.
> .env.development.local … starting a new worktree requires additional setup and
> isn't as simple as just checking out a new branch." — _1tem / pjm331,
> [Conductor HN](https://news.ycombinator.com/item?id=44594584)

> "Most of these agents solutions are focusing on git branches and worktrees, but
> at least none of them mention databases." — 101008,
> [HN](https://news.ycombinator.com/item?id=46368739)

### 2. Agent attention & status — reliably *(demand: highest · effort: medium · asset: in-process pane parsing)*

"Which agent needs me?" is the founding pain of the category — and even the
leader does it unreliably (hook-vs-OSC races, blank sidebars when hooks stop).
spyc parses pane output in-process on one message channel: a single
deterministic path is a real reliability edge. Corroborate hooks with PID
liveness and PTY state; never trust hooks alone.

> "But Claude Code's notification body is always just 'Claude is waiting for your
> input' with no context, and with enough tabs open, I couldn't even read the
> titles anymore." — lawrencechen (cmux creator),
> [HN](https://news.ycombinator.com/item?id=47079718)

> "Sometimes the notification fires immediately after Claude finishes its work;
> other times there's a noticeable delay (seconds to tens of seconds)." —
> austinywang (cmux), [#2322](https://github.com/manaflow-ai/cmux/issues/2322)

> A cmux pull request proposed a PID + process-state fallback; its generated
> summary reads: "When structured agent hooks stop updating `set_status`, the
> sidebar can go blank even though a live agent PID is still registered on a
> panel." — [cmux PR #3751](https://github.com/manaflow-ai/cmux/pull/3751),
> fixing [#3749](https://github.com/manaflow-ai/cmux/issues/3749), closed unmerged
> on 2026-09-23. Both #3749 and the flaky-status issue
> [#1027](https://github.com/manaflow-ai/cmux/issues/1027) are still open ([§1i](competitive/cmux.md)).

**herdr update (now competitively urgent):** herdr *shipped* this — a live
blocked/working/done/idle sidebar — and it's their #1 loved feature. But they
build it by **screen-scraping** the agent's terminal UI, so it's their #1 bug
source (46+ detection issues; broke when Claude moved its spinner; invisible to
nix/Happy wrappers; was a no-op on Linux until v0.7.0). The differentiator is no
longer "spyc has agent-status" — it's **"spyc does it reliably."** spyc's win:
build it on the **MCP/hook channel** (cooperative agents *self-report* via the
MCP config spyc already writes) with a tunable scrape *fallback* — dodging
herdr's entire fragility class. This is the spine of `docs/archive/AGENT_AWARENESS_PLAN.md`.

**tuios update (2026-11-03):** tuios built the same thing: the agent's own
report first, then the program's escape sequences and the transcript, screen
rules near last ([§1g](competitive/tuios.md)). "Reliably" is no longer a differentiator by itself; what
remains is execution, such as a held `waiting` that outlives a Stop and nothing
polled at idle (tuios polls each pane's foreground process every two seconds).

**Boards update (2026-12-21):** a board of every agent is the shape the category
has settled on. A herdr user says herdr has one ([§1f](competitive/session-layer.md)), iTerm2's Cockpit and
Session Status tool are one ([§1j](competitive/iterm2.md)), Orca has a bell that holds unread
notifications across worktrees ([§1h](competitive/orca.md)), tuios ([§1g](competitive/tuios.md)) and novadeck ([§1k](competitive/novadeck.md)) have
inboxes that answer, and Rex users build their own ([§1f](competitive/session-layer.md)). spyc already orders
agents for `Space !`, rolls them up per project, and in 3.1 lists them on a
board, grouped by what each needs and why (`Space b`, #2424, #2425), which
`Space !` and the tab's menu say too, and with each agent's branch and
worktree.
On the board a turn can be marked seen, or an agent put off until its state
changes, without a visit (#2426). A row counts the shells and helpers its agent
has in the background, never saying what they are (#2427).
Filed for 3.1:
- a timeline of agent turns from the events log (#2428);
- the progress of a run of worktrees, such as 2 of 3 merged, which needs a
  design first (#2429);
- answering a permission, a plan or a question from the board, which needs a
  design first (#2442);
- marks in the file view on the files an agent is working on, and on a file two
  agents share, which needs a design first (#2443).

### 3. The review loop — diff & merge across worktrees *(demand: high · effort: low, already built · asset: in-house gix diff/show/blame)*

The real ceiling isn't running agents — it's reviewing them. Users sit on 5–10
finished agents and serialize through merging. spyc's syntax-highlighted
side-by-side diff/show per worktree directly attacks this; make per-worktree
review a headline workflow.

> "I often have 5-10 agents with completed plans, and I'm just slogging through
> executing them one at a time." — senordevnyc,
> [HN](https://news.ycombinator.com/item?id=46368739)

> "The real bottleneck isn't human review per se, it's unstructured review.
> Parallel agents only make sense if each worktree has a tight contract." —
> amortka, [HN](https://news.ycombinator.com/item?id=46368739)

**herdr update (now uncontested):** herdr has **no** diff/review — its own
marketing concedes it ("Conductor, Emdash, Superset … review diffs; Herdr
orchestrates live terminals and agent state"), and Claude Squad doesn't either.
spyc's in-house side-by-side diff/show/blame (`gd`/`gD`/`gu`) is therefore the
**only** in-process review loop in the TUI lane. This should move to the *front*
of the wedge, not sit at #3. (Bonus: because spyc reviews in its own pager, it
sidesteps herdr's "`less`/`man`/git-pager unusable inside panes" OSC-leak bug,
[#816](https://github.com/ogulcancelik/herdr/issues/816) — a whole bug category
spyc structurally doesn't have.)

**tuios and herdr update (2026-11-03): contested again.** tuios ships diff
review with hunk staging and notes on lines that go back to the agent as one
message ([§1g](competitive/tuios.md)). herdr's desktop app has a changes view, and its herdr-reviewr
plugin sends review comments back to the agent ([§1a](competitive/herdr.md)). spyc's is no longer the
only review loop in the TUI lane. What stays spyc's is
review in-process through gix, inside the file manager, with no shelled git to
fill a disk ([tuios #1078](https://github.com/Gaurav-Gosain/tuios/issues/1078)).

### 4. Session persistence that survives a hard kill *(demand: high · effort: medium · asset: existing session save / `-r`)*

cmux's "only reason I can't use it" blocker, open since 2026-04-11 and still
open on 2026-12-12: state lost on
non-graceful exit. Lesson for spyc — periodic autosaves must be
recovery-sufficient on their own, never a thin fallback to a quit-time flush that
`SIGKILL` truncates. Assume the process can die at any instant.

> "In the weekends I close work related apps, cmux included. And if my computer
> restarts, then I loose all current tabs and workspaces." — Seluj78,
> [cmux #2823](https://github.com/manaflow-ai/cmux/issues/2823#issuecomment-4231347935)

> "Kind of crazy this hasn't been prioritized. I'd like to recommend to people
> but it's hard to with this bug." — clounie,
> [cmux #2823](https://github.com/manaflow-ai/cmux/issues/2823#issuecomment-4753008047)

**herdr update (where herdr beats spyc — and why we don't chase it):** herdr
solves this *architecturally* with a detach/reattach daemon whose PTYs survive
client close and even a binary upgrade (live handoff via FD-passing). That's a
genuine advantage we can't claim parity on — but adopting a daemon would fight
spyc's single-process MVU/sync core, and herdr pays for it (macOS responsible-
process/TCC loss on handoff, [#808](https://github.com/ogulcancelik/herdr/issues/808);
a 7.8k-line headless server). **spyc's answer was "resilient autosave, not a
daemon"** until 2026-11-12: make periodic state saves recovery-sufficient
against `SIGKILL`, and capture richer layout + per-pane cwd so `-r` rebuilds
faithfully. **It is now a jar per pane in 3.0** ([§1a](competitive/herdr.md)'s update of that date): a
process per pane keeps its PTY through an upgrade or a crash of spyc, and
spyc's single-process core stays whole. Autosave still matters for a reboot.

### 5. Resource awareness at scale *(demand: medium · effort: medium · asset: process-stat tracking)*

Many parallel agents OOM the machine with no backpressure — and Anthropic closed
the request as `NOT_PLANNED`, leaving it to tools. spyc already tracks
process/file state; a per-pane resource readout or a "too many agents" warning is
addressable and differentiated.

> "Spawn five parallel sessions on a 16 GB Mac Mini and you get OOM kills —
> there's no shared scheduler, no memory backpressure … Anthropic closed the
> maxParallelAgents feature request (#15487) as NOT_PLANNED." — xinhat
> (Centurion), [HN](https://news.ycombinator.com/item?id=47385034)

### 6. Many-pane layout without the squish *(demand: medium · effort: medium · asset: list-driven model)*

Tiled panes shrink to unusable past a handful of agents; users want
focus-grows / background-shrinks, or scrollable strips. And auto-reordering by
notification breaks keyboard muscle memory — a direct warning for spyc's
vi-navigation: **keep pane indices stable.**

> "When you keep appending vertical terminals to the right … They all get
> squished … I would love a horizontal scroll at the bottom." — snisarenko,
> [HN](https://news.ycombinator.com/item?id=47111737)

> "[Auto-reordering] makes the keyboard shortcut for a given conversation change
> all the time, which is a cognitive burden for me." — sltr,
> [HN](https://news.ycombinator.com/item?id=47091352)

---

## 4. Positioning — the wedge and the objections

### The one-line wedge

> The vi-driven **file manager** you already live in — that also spins up
> worktrees, watches what each agent is doing, and **reviews their diffs
> in-process** — without leaving your terminal or trusting a GUI with your repos.
> Terminal-native and cross-platform like the multiplexers, but a real file &
> review tool, not just a way to switch between agents.

> **vs the GUIs** (cmux/Conductor/supacode): cross-platform, local-first, no
> OAuth. **vs the Rust-TUI twin** (herdr) and Claude Squad: a *file manager* with
> an *in-process review loop* and an *MCP bridge* — none of which they have. Lead
> with file-manager + review; "terminal, cross-platform, Rust" is table stakes
> now, not the wedge.
>
> **2026-11-03:** herdr's desktop app now has a changes view and a file browser,
> and tuios ships review ([§1a](competitive/herdr.md), [§1g](competitive/tuios.md)). Still spyc's alone: a file manager and
> review *in the terminal*, and the MCP bridge.
>
> **2026-11-23:** Orca ([§1h](competitive/orca.md)) is a cross-platform GUI with review that talks back
> to the agent, so "vs the GUIs: cross-platform" no longer holds for the largest
> of them. Against Orca the case is the terminal itself (SSH, no display, no app
> on the client), the file manager, the keyboard, and weight.

Structural advantages back it — but note which competitor each one beats:

- **Cross-platform moat *(vs the GUI lane only)*.** The GUI leaders are
  macOS-only and can't easily cross it (Swift/AppKit); Linux/SSH/Windows users
  are locked out, and are spyc's natural early adopters. **Caveat: this does
  *not* differentiate from herdr or Claude Squad**, which are cross-platform too
  — against them the moat is file-manager + review, below. Demand vs the GUIs is
  so large the community shipped 4+ Linux forks of cmux:
  > "Since last week, I've fallen in love with cmux, however as a main linux
  > user the non support broke my heart. So I decided to build my own:
  > cmux-for-linux." — cai0baa,
  > [cmux #330](https://github.com/manaflow-ai/cmux/issues/330)
  >
  > "I don't deserve to own my Windows system." — countfeng,
  > [Conductor HN](https://news.ycombinator.com/item?id=44594584)
- **Local-first trust.** In-process gix, no GitHub OAuth, no argv rewriting of
  the agent. Both Conductor and cmux took trust hits spyc structurally avoids:
  > "Full read-write access required to all your Github account's repos. Not just
  > code. Settings, deploy keys. The works… you're asking for the keys for the
  > kingdom." — itsalotoffun,
  > [Conductor HN](https://news.ycombinator.com/item?id=44594584)
  >
  > "It feels like the latest update was compromised, and I don't feel safe
  > executing Claude code in this terminal with it." — BartInTheField, on cmux
  > silently injecting `--allow-dangerously-skip-permissions`,
  > [cmux #3547](https://github.com/manaflow-ai/cmux/issues/3547)
- **Not just a multiplexer *(vs herdr / Claude Squad)*.** This is *the* point
  against the Rust-TUI twins. Claude Squad / agent-deck switch sessions; herdr is
  the best-in-class multiplexer + agent-status sidebar — but all three are still
  *multiplexers*. spyc is a full vi **file manager** (git-status gutter, marks,
  harpoon, picks, frecency) with an **in-process review loop** (diff/show/blame,
  `gd`/`gD`/`gu`) and an **MCP bridge** that grounds the agent in your view —
  three things herdr's README confirms it has none of. The multiplexer is a
  feature of spyc; for herdr it is the whole product.

### The label: should spyc call itself an "agent IDE"? (2026-11-23)

The owner asked whether spyc should rebrand as an "Agent IDE". What this pass
found:

- **The name is Orca's, and crowded.** Orca's home page leads with "Ship 100x
  with the agent IDE" and tags its repository `agent-ide` ([§1h](competitive/orca.md)). "Agentic
  Development Environment" is the self-description of Warp 2.0
  ([44366972](https://news.ycombinator.com/item?id=44366972)), JetBrains Air ([46139905](https://news.ycombinator.com/item?id=46139905)), Emdash ([47140322](https://news.ycombinator.com/item?id=47140322)),
  OpenChamber ([49233448](https://news.ycombinator.com/item?id=49233448)), Spotify's Xirp ([49245118](https://news.ycombinator.com/item?id=49245118)) and at least
  eight smaller Show HNs; even the terminal form is taken ("Show HN: Tmux-IDE,
  OSS agent-first terminal IDE", [47428868](https://news.ycombinator.com/item?id=47428868)). Users already treat the label
  as a sign of sameness: "all these 'ADE's are mostly the exact same" (vulture916,
  [49235682](https://news.ycombinator.com/item?id=49235682)).
- **§1's takeaway applies.** "Mindshare is now a moat. spyc needs a sharp
  one-line wedge or it disappears into this list." Under "agent IDE", spyc is
  the twentieth entry, beside a 134k-star tool that owns the term.
- **"IDE" promises an editor.** Orca's most-wanted requests are an editor's
  (language servers, VS Code, a vim mode) and its sharpest criticism is its
  editor ("just pathetic", [§1h](competitive/orca.md)). spyc hands files to `$EDITOR` by design, and the
  objection below already records the warning: "You will end up reinventing an
  IDE."
- **What the instinct gets right.** "File commander" no longer covers what spyc
  is. Most of 2026's work went into the agent half: jars, the HUD, attention,
  MCP, worktrees, several projects. Someone looking for an agent tool would not
  find spyc under its current descriptor.

**Recommendation: keep the noun, widen the descriptor.** The north star ("The
file commander is the noun the agent operates on") is the one claim nobody in
the list can make, so it stays. The descriptor in `BRAND.md`, the README and the
crate description ("terminal file commander") should name both halves, for
example:

- "A terminal workspace for coding agents, built around a file commander they
  can see."
- "Run your coding agents in the terminal, beside a vi file commander they can
  see."

Use "ADE" and "agent IDE" as search terms rather than as the name: in crate
keywords, repository topics, and a "spyc and Orca" comparison page, so someone
searching the category finds spyc and sees how it differs. If spyc does take a
category word, "terminal ADE" is more distinct than "agent IDE", though
Tmux-IDE sits close to it. This pass changes no brand copy; the label is the
owner's decision.

### Objections to pre-empt at launch

- **"tmux already does this."**
  > "You can already do that, in the terminal. Open your favourite terminal, use
  > splits or tmux and spin up as many claude code or codex instances as you
  > want." — submeta, [HN](https://news.ycombinator.com/item?id=46860355)

  *Answer:* tmux gives you panes; it doesn't give you worktree lifecycle, a
  git-status gutter, file navigation, or agent-status awareness in one model. The
  integration is the product.

- **"Why do you need 10 agents?" (scale skepticism).**
  > "Just why do you need 10 parallel agents … maybe a couple of things in
  > parallel could be useful, but more often the need is not for 'one more jira
  > ticket.'" — xmonkee / kaffekaka,
  > [HN](https://news.ycombinator.com/item?id=46368739)

  *Answer:* don't chase the "50 agents" vanity number. Nail the **2–4 agent**
  case with low friction and great review.

- **Tool fatigue.**
  > "It is really hard to justify tools like these, where you need CC + this tool
  > + some other tools." — maxdo,
  > [HN](https://news.ycombinator.com/item?id=46368739)

  *Answer:* spyc isn't another layer — it's the file/process manager you'd run
  anyway, that also manages agents. "One tool you already live in."

- **"Will it get my Claude account banned?"**
  > "And people are getting suspended left and right for using such tools." —
  > cocotheape, r/Jetbrains, 2026-12-21 ([§1h](competitive/orca.md)'s update)

  *Answer:* spyc runs the unmodified `claude` you signed in to, in a terminal,
  and adds hooks, a status-line wrapper and an MCP server through Claude Code's
  own settings, after a `[Y/n]`. Anthropic's Claude Code legal page says its
  credential rules do not "prevent an end user from signing in to the unmodified
  Claude Code binary with their own Claude subscription". spyc never runs
  `claude -p` or the Agent SDK on your login, and never stores or relays a
  Claude login or session token. Say this plainly, and keep it true.

- **Scope discipline.**
  > "My two cents — don't do it. There's plenty of terminal editors … You will
  > end up reinventing an IDE." — danw1979 (re: adding an editor pane),
  > [HN](https://news.ycombinator.com/item?id=47109046)

  *Heed it:* the community punishes scope creep. cmux's embedded browser is one
  of its biggest stability liabilities. Stay a focused primitive.

---

## 5. Go-to-market

**The biggest GTM finding, three times over:** the HN breakouts that mattered
for lazygit, Atuin, and Helix were **organic re-posts by other people**, not the
authors' own Show HN.

> "I had taken a few stabs at publicising it in the weeks prior which fell on
> deaf ears. When I eventually posted to Hacker News I was so sure nothing would
> come of it that I had already forgotten about it by that afternoon." — Jesse
> Duffield, [lazygit, 5 Years On](https://jesseduffield.com/Lazygit-5-Years-On/)

> "The inflection points … were mostly Hacker News and Reddit. I tried posting on
> Hacker News myself a few times, and it just never really picked up. It's always
> been when other people post it." — Ellie Huxtable (Atuin),
> [Changelog #579](https://changelog.com/podcast/579)

> "I posted this on r/rust to get some feedback, definitely wasn't prepared to
> expose it to HN yet." — archseer (Helix), on the 657-point front-page thread,
> [HN](https://news.ycombinator.com/item?id=27358479)

**Implication:** seed early to a friendly niche (r/rust, r/commandline), make it
demoable enough that fans carry it to HN. Don't bank on your own submission.

**herdr is a fresh cautionary datapoint:** despite ~7.4k stars, herdr's own Show
HN scored **5 points, 0 comments** ([48247248](https://news.ycombinator.com/item?id=48247248)),
and it has effectively *no* organic Reddit/lobste.rs/HN-front-page discussion —
its momentum is GitHub-star + SEO-blog amplification, not community debate. Stars
are not the same as a discussion breakout; the organic-repost pattern above is
still the lever that matters.

### The repeatable levers a solo/small team controls

- **The README is the storefront.** "I don't have a standalone landing page or
  docs site. I keep everything in the repo, which means you're always one click
  away from starring." — Duffield. *(But stars ≠ usage — track Homebrew /
  crates.io install counts as the real adoption signal.)*
- **Crisp README + one-line install.** "A lot of the marketing is down to just
  having a readme that's very clear as to what it is … I tried to make the
  install very, very straightforward … the friction for people giving it a try
  is very low." — Huxtable.
- **HN tone.** "Don't write in a marketing, sales, or PR style. It doesn't work
  on HN. Talk to readers as peers … Be humble. Don't say nice things about
  yourselves; let the work speak." —
  [HN Launch guidelines](https://news.ycombinator.com/yli.html). Put a
  copy-paste install in the post and answer every comment personally on launch
  day.
- **Discoverability drives adoption.** Zellij's creator argues on-screen
  keybinding hints let new users succeed without learning lore upfront. spyc is
  vi-keyboard-driven with a help overlay — an always-visible hint bar is both an
  on-ramp and a thing worth showing in the demo.
  ([Why Zellij?](https://poor.dev/blog/why-zellij/))

### Channel plan

| Channel | When | Notes |
|---------|------|-------|
| **r/rust · r/commandline** | First | Warm-up venue, not launch. Post for feedback (the Helix/Atuin pattern); organic HN momentum starts here. |
| **awesome-ratatui PR** | First | One-line PR, `- [name](link) - desc.` format, one per suggestion → Development Tools. Near-zero effort, exact audience. ([contributing](https://github.com/ratatui/awesome-ratatui/blob/main/contributing.md)) |
| **awesome-tuis PR** | First | ~19.5k★ general TUI directory; bar is "actively maintained, not a wrapper." File Managers / Development. ([repo](https://github.com/rothgar/awesome-tuis)) |
| **Terminal Trove** | Soon | Self-serve form; **requires an image/GIF/MP4 preview** (we now have the demo GIF). Need a ~100-char tagline + 250–300-char description. ([post](https://terminaltrove.com/post/)) |
| **This Week in Rust** | Soon | PR to `drafts/`, one project/week. Bare links discouraged — frame as Rust-specific learnings. Also angle for Crate of the Week. ([README](https://github.com/rust-lang/this-week-in-rust)) |
| **Show HN** | When ready | Ignition, but don't rely on your own post. Demoable + seeded first; peer tone; frictionless try-it; answer everything. Low scores aren't fatal (Atuin: 48 pts → 30k★). ([yli.html](https://news.ycombinator.com/yli.html)) |
| **A conference talk** | Optional | A genuine talk (FOSDEM-style) gave Atuin a shareable, non-salesy bump. |

Channels with no signal worth pursuing for this category: Product Hunt, dev.to,
lobste.rs (niche, low reach).

---

## 6. Immediate next moves, ranked

Reordered after the herdr deep dive ([§1a](competitive/herdr.md)): the **review loop is now the single
uncontested wedge**, and **agent-status is competitively urgent but must be done
the reliable (MCP/hook) way**, not herdr's fragile scrape.

> **2026-11-03:** tuios ([§1g](competitive/tuios.md)) now ships both a review loop and self-report-first
> status, and herdr ([§1a](competitive/herdr.md)) has review in its desktop app and an API for agents to
> report themselves, so moves 1 and 2 are no longer uncontested. They still lead, on
> execution (in-process git, the file manager, nothing awake at idle) rather than
> on being the only ones.
>
> **2026-11-23:** Orca ([§1h](competitive/orca.md)) sends review notes and failing checks back to the
> agent, and marks a finished turn unread until it is seen. Move 6 now also owes
> the descriptor decision in §4 ("The label").

1. **Make per-worktree diff review a headline workflow** *(now THE wedge; mostly
   built).* No other TUI-lane tool has an in-process review loop — herdr concedes
   it outright. spyc has in-house diff/show/blame (`gd`/`gD`/`gu`); surface it as
   "review & merge across your agents," and lead the README with it.
2. **Reliable agent-status — the differentiated way** *(founding pain; herdr
   shipped it fragile).* Per-pane running/blocked/idle/done, but built on the
   **MCP/hook self-report channel** (cooperative agents report via the config
   spyc already writes) with a tunable scrape *fallback* — dodging herdr's 46+
   detection bugs. Stable pane indices for vi muscle memory. Plan:
   **`docs/archive/AGENT_AWARENESS_PLAN.md`**.
3. **Ship the worktree-bootstrap story** *(highest unmet demand; design spike
   first).* Make "new worktree carries your untracked files / runs your setup
   hook" first-class. Nobody owns it; spyc's graveyard machinery is the start.
4. **Resilient session autosave** *(herdr beats us architecturally — pick the
   cheaper win).* Make periodic saves `SIGKILL`-recovery-sufficient and capture
   richer layout + per-pane cwd for `-r`. The detach/reattach half is no longer
   ruled out: 3.0's jar per pane answers it without a daemon holding the Model
   ([§1a](competitive/herdr.md)'s update of 2026-11-12).
5. **Land the discovery PRs + Terminal Trove** *(low effort; demo GIF ready).*
   awesome-ratatui, awesome-tuis, Terminal Trove. Permanent, on-audience, before
   any HN attempt.
6. **Tighten the README around the sharpened wedge** *(low effort).* Lead with
   file-manager + in-process review (the uncontested ground), not
   "cross-platform Rust TUI" (herdr owns that too). Pre-empt the tmux objection.
   (v1 reframe + demo GIF landed in PR #507.)

---

## Sources

Primary sources, all fetched and verified:

- **HN threads:** cmux Show HN ([47079718](https://news.ycombinator.com/item?id=47079718)),
  cmux multiplexer ([45596024](https://news.ycombinator.com/item?id=45596024)),
  Superset ([46368739](https://news.ycombinator.com/item?id=46368739)),
  Conductor ([44594584](https://news.ycombinator.com/item?id=44594584)),
  Claude Squad ([44630194](https://news.ycombinator.com/item?id=44630194)),
  Helix ([27358479](https://news.ycombinator.com/item?id=27358479)), and many
  child comments.
- **GitHub issues:** manaflow-ai/cmux (#330, #1012, #2322, #2823, #3547, PR #3751,
  #4529, #6584, #6593, #6598, #6599) · supabitapp/supacode (#436, #441, #443,
  #444, #445, #448) · smtg-ai/claude-squad and asheshgoplani/agent-deck repos.
- **GTM:** [lazygit "5 Years On"](https://jesseduffield.com/Lazygit-5-Years-On/) ·
  [Atuin / Changelog #579](https://changelog.com/podcast/579) ·
  [Why Zellij?](https://poor.dev/blog/why-zellij/) ·
  [HN Launch guidelines](https://news.ycombinator.com/yli.html) ·
  This Week in Rust + Terminal Trove + awesome-ratatui/awesome-tuis submission
  docs.
- **Review:** [rywalker.com/research/supacode](https://rywalker.com/research/supacode).

- **Boards and logins ([§1f](competitive/session-layer.md), [§1h](competitive/orca.md), §3 and §4 updates, 2026-12-21):** the
  r/Ghostty [thread](https://www.reddit.com/r/Ghostty/comments/1yojhoy/rex_i_made_a_board_that_shows_which_of_my_coding/)
  and the r/Jetbrains thread "How is Orca doing it but JetBrains can't?", both
  copied from the page by the owner (Reddit refuses automated fetches; the
  second's link was not found) ·
  [raptorpack](https://github.com/evgeny-golubev/raptorpack) README,
  `CHANGELOG.md`, `LICENSE` (MIT; the API reports NOASSERTION) and counts via
  the GitHub API — **ideas only, no code reused** · Orca's `package.json`,
  `src/main/claude/` and `src/main/claude-accounts/` via the GitHub API · Anthropic's [Claude Code legal and compliance](https://code.claude.com/docs/en/legal-and-compliance)
  and [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview)
  pages, fetched 2026-12-21 · spyc's `src/agent/claude_credential.rs`,
  `src/agent/claude_metrics/account.rs` and `src/wiring/claude.rs`.

**Verification caveats.** Six mined quotes were discarded because the text was
real but credited to the wrong author (e.g. a comment by the cmux dev attributed
to a different commenter) — they are *not* used here. One cmux issue (#4005, the
argv-denylist breakage) had its body verified but its comments unreachable, so
only the body claim is relied on. X/Twitter quotes were login-gated and verified
via indexed snippets rather than direct fetch. All counts/versions are mid-June
2026 and will drift.
