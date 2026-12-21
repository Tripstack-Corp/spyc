# Competitive review & go-to-market — AI coding-agent managers (+ the file-manager lane)

Competitive analysis of the AI coding-agent orchestration tools spyc shares a
category with, plus a go-to-market plan — grounded in **verified user voices**,
not vendor marketing. Every quote below was fetched from its source and checked
for verbatim text and correct attribution. spyc straddles two lanes — the
agent-manager category (§1, §1a–§1c) and the TUI **file-commander** lane, whose
incumbent Yazi is covered in §1d (folded in 2026-07-01 from the standalone Yazi
review; the raw original is archived at `docs/archive/YAZI_COMPETITIVE_REVIEW.md`)
and whose minimalist counterweight lf is covered in §1e. §1f records a third
thing — the **session layer** beneath both lanes (Superlogical, zmx), added
2026-09-04 on a stated-facts basis rather than the mine-and-verify standard, and
brought to that standard on 2026-11-03.
§1g covers tuios, a Go multiplexer that grew an agent inbox, added 2026-11-03.
§1h covers Orca, the Electron "agent IDE" that is now the largest tool in the
category, added 2026-11-23. §1i covers cmux, the macOS terminal whose attention
features set the bar, added 2026-12-12. §1j covers iTerm2, the incumbent Mac
terminal, which added agent status in 2026, added 2026-12-20. §1k covers
novadeck, an Electron app whose inbox answers agents' prompts, added 2026-12-21.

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
> **Third pass (2026-08-12)** added §1e (lf) on the same standard: repo counts,
> releases, contributors and per-author commit history from the GitHub API; the
> feature surface read from lf's own `doc.md`/`CHANGELOG.md` at master rather than
> a summary; and **every quote re-fetched from HN's Firebase item API** for author
> and timestamp, because a search-engine snippet is not attribution. Two stale
> spyc-side rows in §1d were corrected in the same pass (mouse support, Yazi's
> star count).
>
> **Fourth pass (2026-11-03)** added §1g (tuios) on the same standard, and
> corrected the claims it made stale: needs 2 and 3 in §3, the first two moves
> in §6, and herdr's star count in §1. The same pass appended dated updates to
> §1a (herdr's relicence, funding and desktop app) and §1f (Rex's beta and OSC
> 7501), bringing §1f to the mine-and-verify standard.
>
> **Fifth pass (2026-11-12)** recorded spyc's own change of answer: 3.0's
> durable sessions are a jar per pane (ROADMAP's decisions log, 2026-11-12),
> so "not a daemon" in §1a, §3 and §6 is corrected, with a dated update in §1a.
>
> **Sixth pass (2026-11-23)** added §1h (Orca) on the same standard, updated
> Conductor's row in §1 (it is joining Meta), noted in §1 and §4 that the GUI lane
> is no longer macOS-only, and added a section to §4 on whether spyc should call
> itself an "agent IDE".
>
> **Seventh pass (2026-12-12)** added §1i (cmux) on the same standard and
> rewrote cmux's row in §1, whose 80 GB OOM and wrapper claims were each one
> release, fixed the same day (80 GB growth from WebKit, #4188, is still open).
> It corrected four cmux citations: cmux #3751 is a pull request that was closed
> unmerged, not a change cmux made; the #2823 quote in §3 joined two authors and
> is split; and two quotes gained words or punctuation their sources have
> (lawrencechen's comma, BartInTheField's "with it").
>
> **Eighth pass (2026-12-20)** added §1j (iTerm2) on the same standard, and a
> row for it in §1.
>
> **Ninth pass (2026-12-21)** added dated updates to §1f (a Rex user's agent
> board, and raptorpack) and §1h (Orca's chat view and Anthropic's login rules),
> a boards update to §3's need 2 listing #2424 to #2429, and an objection to §4.
> It also added §1k (novadeck) and a row for it in §1, on the project's own
> text and code, without user voices. Reddit refuses automated fetches, so its
> quotes were copied from the pages by the owner on 2026-12-21; the r/Jetbrains
> thread's link was not found.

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
are not** — and the deep dive in §1a confirmed (June 2026) herdr had *none* of these: a real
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
§1h.) The **terminal/cross-platform
lane** is where spyc lives — and it already has occupants.

| Tool | Lane | What it is · signal |
|------|------|---------------------|
| **Claude Squad** | TUI · cross-plat | 7.9k★ · Go · tmux+worktrees, AGPL. The terminal incumbent; "works like you'd expect," but dinged for clunky UX and no uninstall script. |
| **herdr** | TUI · cross-plat | ~47.8k★ (2026-11-03; ~7.4k in June) · **Rust** · Apache-2.0 (AGPL until July) · YC F26, $6M seed. The closest twin — live agent-status sidebar (blocked/working/done/idle), detach/reattach daemon + live binary handoff, a Unix-socket orchestration API with **wait/subscribe** verbs, 15+ agents. But **no MCP**, and its terminal UI has **no file manager or diff/review** (its desktop app, 2026-10-16, adds both) — and its two headline features (hook-free status detection, persistence) are exactly where its bug reports cluster. See §1a. |
| **tuios** | TUI · cross-plat | 6.3k★ · **Go** · MIT, one maintainer behind ~90% of commits, ~1M lines in 14 months. A client/daemon window manager with an agent **Inbox** that answers approvals, review with notes sent back to the agent, fan-out and checkpoints, plus a browser client and phone pairing; it answers herdr's socket API. No file manager. See §1g. |
| **Orca** | GUI · **cross-plat** + phones | **134k★** (2026-11-23) · Electron/TypeScript · MIT · Stably AI, YC. Calls itself "the agent IDE" and is the largest tool here by far: agents as a CLI or a chat, worktrees, review notes sent back to the agent, a coordinator that starts workers, SSH hosts and cloud VMs behind a local UI, a phone app, and bots asked from Slack. Users praise remote and mobile; the tracker shows the weight of an Electron app (multi-GB memory, freezes) and an `orca` CLI that lets any agent type into any terminal. No file manager, no vim mode. See §1h. |
| **cmux** | GUI · macOS | **29k★** (2026-12-12) · Swift/libghostty · GPL-3.0 app, BUSL server parts · Manaflow, YC. Users love its notification rings and vertical tabs. The 80 GB OOM of 0.64.8 and the wrapper that enabled bypass mode were each fixed the same day (WebKit memory growth is still open); what lasts is lost sessions on restart, status dots users don't trust, and no Linux GUI (its most-reacted issue). `cmux ssh` (March) runs agents on a host behind the Mac UI. Work has moved to cmux NEXT, whose `cmux server`, like the separate cmux TUI, runs on Linux. A file explorer and a diff viewer, but no keyboard file commander. See §1i. |
| **iTerm2** | GUI · macOS | **18.4k★** (2026-12-20) · Objective-C/Swift · GPL v2 or later · one maintainer (94% of 2026's commits), donations. The incumbent Mac terminal, and one that spyc's Mac users run spyc in. 3.7 (September) added agent status on each tab from Claude Code hooks, the Cockpit and Workgroups with Diff and Code Review peers; point releases added OSC 7501 (3.7.5), a "background" status (3.7.8) and an offer to resume each agent's conversation after a reboot (3.7.10). Its hooks run on every tool call, and the tracker shows the cost (WindowServer exhaustion, timeouts). No file manager or worktrees; no MCP. See §1j. |
| **novadeck** | GUI · **cross-plat** + server | **104★** (2026-12-21) · Electron/TypeScript · GPL-3.0-or-later · one author (1,486 of 1,520 commits), three months old, several releases a day. Agent CLIs in real terminals with its own plugin (hooks and MCP); an **Inbox** that answers permission prompts, plans and questions from one place; agents that message each other by handle; a worktree per agent with its PR and checks; a live Files tree marking which agent is writing each file. A headless Linux server and phone pairing. No account, no telemetry. See §1k. |
| **supacode** | GUI · macOS 26 | Worktree command-center; beta, single-maintainer (~1,574 commits by one person), "Other" license, macOS-26-only floor, ~1k Homebrew installs/qtr. |
| **Conductor** | GUI · macOS | Cloud/GitHub-OAuth model triggered a trust backlash ("keys for the kingdom"); "silicon only." Announced it is joining Meta (2026-11-04); its announcement now says it will still be developed. Users moving off it name Orca (§1h). |
| **Superset** | GUI · macOS | "Run 10 parallel agents"; surfaced the review-bottleneck and DB-isolation debates. |
| **agent-deck** | TUI · cross-plat | 338★ · Go · MIT. Feature-maximalist: MCP socket pooling (claims 85–90% memory reduction), status-transition notifications, cost dashboard, "conductor" agents. |
| **psmux** | TUI · **Windows** | Rust · "the native Windows tmux" (ConPTY, reads `.tmux.conf`, 83 tmux commands). A **multiplexer**, not a manager — its one agent feature renders Claude Code teammate agents into panes. No file manager, MCP, git, or context-sharing. Different lane (Windows) + different layer. See §1b. |
| **claude-code-ide.el** | editor plugin | 1.6k★ · 109 forks · Emacs. The closest **architectural** twin outside the TUI-manager space: Claude Code runs in a hosted terminal pane (vterm/eat/ghostty) behind a **bidirectional MCP bridge** that pushes live editor context (file, selection, diagnostics, project) to Claude automatically. Different host (a 40-year-old editor, not a file commander) and different center of gravity — the buffer/editor is the noun, dired is a visited mode, not the driving UI. See §1c. |
| **Yazi** | TUI · cross-plat · **file manager** | ~41.3k★ (2026-08-12) · Rust · the gold-standard TUI file commander (image preview, plugins + package manager, async scheduler). A *different lane* — no agent concept, no MCP; it sets the bar for the file-manager half of spyc's identity, not the agent half. See §1d. |
| **lf** | TUI · cross-plat · **file manager** | 9.5k★ · Go · MIT · ranger-inspired minimalist, now **community-maintained** (founder's last commit 2024-03-31). Ships the lane's only external **read+write** control surface (`lf -remote send`/`query`) — yet zero agent framing, and its README *Non-Features* (no tabs, no builtin pager/editor, no builtin file ops) are the precise inverse of spyc's integration bet. See §1e. |
| **Superlogical** | session layer | Launched 2026-07-29 · Hashimoto, Pearkes, Monk, Simpson · Notable Capital + Amplify Partners. Server-side terminal multiplexer on MIT libghostty — "the multiplexer for all work." Its terminal, **Rex**, has been in **public beta since 2026-10-05**: closed source, a native client plus servers. It authored **OSC 7501**, the status escape Claude Code and Codex now emit. A *layer beneath* spyc, not a manager. See §1f. |
| **zmx** | session layer | Zig · the unbundled form of tmux persistence: daemon per session over a unix socket, passthrough to the PTY, libghostty-vt as a shadow state machine for rehydrating a client on reattach. Deliberately **no windows, tabs or splits**. See §1f. |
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

## 1a. herdr — the closest twin (deep dive, June 2026)

*The deep dive below is as of June 2026. herdr has since relicensed, raised a
seed round and shipped a desktop app: see the update at the end of this
section.*

[herdr](https://github.com/ogulcancelik/herdr) — *"agent multiplexer that lives
in your terminal."* Rust TUI, ~7.4k★ / 457 forks, v0.7.1 (2026-06-24, ~935
commits), single maintainer, **dual AGPL-3.0 + commercial**. A **client/server
daemon**: PTYs live in a headless background server, the TUI is a thin client.
Headline features: a live **agent-status sidebar** (🔴 blocked / 🟡 working / 🔵
done / 🟢 idle), **detach/reattach** + experimental **live binary handoff**
(processes survive an upgrade), a **Unix-socket orchestration API**, mouse-native
panes, 18 themes, 15+ agents, remote SSH attach. No file manager, no diff/review,
no MCP.

### What users actually say (verified)

Discussion footprint is **thin and GitHub-star-driven, not community-driven** —
herdr's own Show HN scored **5 points, 0 comments**
([48247248](https://news.ycombinator.com/item?id=48247248)); most "reviews" are
SEO/AI blog spam. The genuine voices, fetched and verified:

- **The agent-status sidebar is the real hook.** "The one thing that [tmux] never
  did well was tell me which agent needed me. In tmux I cycle through windows …
  the only way to find out is to go and look at each." — Matt Coles,
  [coles.codes](https://coles.codes/posts/herding-agents-with-herdr/). "Herdr
  gives you a shared screen: who's blocked, who finished, who's still working."
  — max_tokens, [maxtokens.ai](https://maxtokens.ai/posts/herdr-agent-multiplexer/).
- **Detach/reattach over SSH + single Rust binary (no Electron)** is the #2 loved
  trait. "The part that wins me over on a flaky ssh connection is detach and
  reattach … the most natural fit I've come across." — Matt Coles (ibid).
- **It beat cmux on cross-platform + remote** — the same wedge spyc claims (in
  May 2026, two months after `cmux ssh` shipped; see §1i):
  > "a week ago I was using cmux but its osx only and doen't work on remote
  > terminals. then I switched to herdr" — cultofmetatron,
  > [HN](https://news.ycombinator.com/item?id=48220211)
- **Young-project caution is universal** — both independent reviewers keep tmux
  as a fallback. "It's brand new, v0.1.x … you're betting on something young, so
  I've kept my tmux config around as a fallback." — Matt Coles (ibid).
- **No sandboxing is a noted gap;** one user is openly tempted to a non-terminal
  tool over it. "i'm currently using herd[r] … along with Nono for sandboxing …
  I do think about something that works outside the terminal may be nicer." —
  jpeeler, [HN](https://news.ycombinator.com/item?id=48424303).

### The decisive signal: its two headline features are its two biggest bug clusters

herdr's issue tracker (surveyed via `gh`, 2026-06-26) tells the strategic story.
Of the last ~120 closed issues, **46+ are agent-detection failures** — because
detection is **screen-scraping** the agent's terminal UI (OSC titles + Braille
spinner glyphs + body text). Every agent-side cosmetic change or non-standard
launcher silently breaks it:

- Claude moved its spinner into the body → status stuck
  ([#671](https://github.com/ogulcancelik/herdr/issues/671),
  [#634](https://github.com/ogulcancelik/herdr/issues/634),
  [#673](https://github.com/ogulcancelik/herdr/issues/673)).
- nix/Happy-wrapped Claude is invisible to process-name matching
  ([#803](https://github.com/ogulcancelik/herdr/issues/803),
  [#773](https://github.com/ogulcancelik/herdr/issues/773)).
- On **Linux, live agent status was a no-op entirely** until v0.7.0
  ([#656](https://github.com/ogulcancelik/herdr/issues/656),
  [#655](https://github.com/ogulcancelik/herdr/issues/655)) — detection is
  macOS-first.

Because herdr **owns a full terminal emulator**, it also inherits every VT/PTY
bug a multiplexer has — and the worst one is a clean spyc win: `less` / `man` /
git-pager are *"unusable inside panes"* because OSC 2/7 leak as literal text
([#816](https://github.com/ogulcancelik/herdr/issues/816)). And the daemon
architecture bites in macOS-specific ways — the live-handoff server loses
responsible-process attribution, breaking the 1Password CLI forever
([#808](https://github.com/ogulcancelik/herdr/issues/808)). Notably, herdr users
are *requesting* the `<repo>.worktrees/<branch>` sibling layout
([#261](https://github.com/ogulcancelik/herdr/issues/261)) that spyc already does
natively, and the most-discussed open feature is a re-think of the agent panel to
lead with *agent + task*, not folder
([#222](https://github.com/ogulcancelik/herdr/issues/222), 10 comments).

### Strategic read

**What herdr validates (good news):** the cross-platform Rust-TUI bet, the
terminal-native trust pitch, and — independently — the *"agents drive the
manager"* pattern (its socket API is the same idea as spyc's MCP bridge). The
demand for "which agent needs me" is now proven, not hypothetical.

**Where herdr beats spyc (be honest):**
- **Persistent detach/reattach of *running* processes** (daemon + live handoff).
  spyc is single-process; `-r` restores tabs + agent conversations, not live
  PTYs. A structural advantage until spyc's 3.0 jars ship: a process per pane
  that owns its PTY and replaces its own binary in place, which leaves spyc's
  single-process MVU core whole (update below).
- **A live, multi-pane agent-status panel shipped.** spyc's is still on the
  backlog. This is a shared gap where herdr is ahead in *ambition*.

**Where spyc wins (the sharpened moat):** all three confirmed absent from herdr —
- **File manager.** herdr is panes/tabs/workspaces; spyc *is* a vi file manager
  (git gutter, marks, harpoon, picks, frecency). Clearest unique identity.
- **In-process diff/review loop.** herdr's own marketing concedes it ("Conductor,
  Emdash, Superset … review diffs; Herdr orchestrates live terminals and agent
  state"). Unmet need #3 is now **uncontested** in the TUI lane.
- **MCP.** herdr's socket is proprietary and drives *its own* panes; spyc speaks
  the protocol agents already discover natively, and grounds the agent in *your
  view* (cwd/cursor/picks/git) — a different, richer axis.

**The one insight that turns herdr's weakness into spyc's feature:** herdr's
status detection is fragile *because it screen-scrapes*. spyc already owns an MCP
server and already lazily writes per-agent config (`write_mcp_config`).
Building agent-status on the **MCP/hook channel** — a cooperative agent
*self-reporting* working/blocked, plus a tunable scrape *fallback* — dodges the
entire #671/#803 fragility class. That is how spyc wins a feature herdr struggles
to keep working. The implementation plan is **`docs/archive/AGENT_AWARENESS_PLAN.md`**.

### Update (2026-11-03): herdr became a funded company

This update is on the same standard as the rest of the section: `gh` for
repository facts, herdr's CHANGELOG and docs at v0.9.5, its blog, and HN items
re-fetched from the Firebase item API.

- **Scale and money.** **47.8k★ / 3.8k forks**, up from ~7.4k in June. herdr
  moved to the `herdrdev` organization at the end of July, joined **Y
  Combinator's F26 batch** on 2026-08-06 ("a solo project reached 25k stars and
  340k downloads, and it became more than one person can carry"), and raised a
  **$6M seed led by Bessemer Venture Partners** on 2026-09-08. Its founder still
  writes most of the code (506 of the 951 commits since June), among 91
  contributors.
- **Apache-2.0, not AGPL.** It was relicensed on 2026-07-22 and shipped in 0.8.0,
  because "I want everyone to use Herdr freely". The licence noted above no
  longer describes herdr.
- **Releases.** v0.9.5 (2026-10-14), with 12 stable releases and 23 previews
  since 2026-06-24. They add a plugin ecosystem (2,030 repositories carry the
  `herdr-plugin` topic), several machines in one window and clients on
  different tabs (0.9.0), and agents that report their own state and resume
  command (`pane report-agent`, 0.9.2).
- **Status still leans on the screen.** Claude Code's and Codex's state still
  comes from detection manifests matched against what they draw; six
  integrations and five agents report for themselves. The detection cluster
  above has grown with the user base, not shrunk: the `agent-detection` label
  holds 142 issues since September, 62 open, such as a Claude question dialog
  reported idle when its footer wraps
  ([#5721](https://github.com/herdrdev/herdr/issues/5721), 2026-10-31).
- **Review and files arrived, in a desktop app.** herdr-app (Apache-2.0,
  2026-10-16; HN [50298436](https://news.ycombinator.com/item?id=50298436), 365
  points) ships a `changes` mod (each file's diff, and a commit) and a `files`
  mod (a lazy, read-only file browser). In the terminal, the community
  [herdr-reviewr](https://github.com/persiyanov/herdr-reviewr) plugin (965★)
  sends review comments on an agent's diff back to it. The terminal UI itself
  still has no diff view or file manager, and herdr has **no MCP server**.
- **Restore** brings back the layout, working directories and focus, and agent
  conversations through native resume for 18 agents or a self-reported resume
  command. Screen history needs an experimental opt-in, and live handoff is
  still experimental.

The review half was what users asked for:

> "Do you plan to support viewing file-diffs for the cwd? Currently I keep zed /
> vscode open on the side to view diffs. It would be great if we could fold
> those into herdr as well" — ramnique,
> [HN](https://news.ycombinator.com/item?id=48835770)

> "And I missed seeing the code diffs and being able to commit changes in VSCode
> … But Herdr app addresses both issues." — tjansen,
> [HN](https://news.ycombinator.com/item?id=50301474)

> "I have such mixed feelings about this - YC means VC means commercialization
> means enshitification." — nlh, [HN](https://news.ycombinator.com/item?id=49201599),
> on the YC news

**What changes in the strategic read above.** The two things it counted as
spyc's moat beside the file manager are each half taken. herdr has review and
file browsing (in a desktop app, not the terminal) and a plugin that returns
review notes to the agent. Its weakness hasn't changed: Claude and Codex status
still rests on reading the screen, and the bug cluster grew with its users.
"Should not chase" a daemon still stood then (see the next update). "Single
maintainer" doesn't: herdr is
a funded company with a desktop product, the category's incumbent more than
spyc's twin, and what stays spyc's alone is the file manager and review inside
the terminal, git in-process, and MCP grounded in the user's working set.

### Update (2026-11-12): spyc's answer to the daemon changed

"Should not chase" rested on one objection: a daemon owning the PTYs and the
Model fights spyc's single-process MVU core. spyc's 3.0 answer avoids it
rather than paying for it. A `spyc-jar` per pane owns that pane's PTY and
nothing else, outlives spyc, and replaces its own binary in place by passing
its descriptors across an `exec`, herdr's live handoff done per pane. spyc
stays one process holding the Model, in a jar of its own when it has to outlive
its terminal. The protocol froze at version 1 after a staged spike on macOS
and Linux (`docs/JAR_PROTOCOL.md`, `docs/drafts/PANE_JAR_SPIKE.md`);
nothing of it has shipped. Until it does, herdr's lead in persistence stands.
herdr's handoff bug ([#808](https://github.com/ogulcancelik/herdr/issues/808),
macOS responsible-process loss) is one the spike checked: with the terminal
that started a jar killed, its program still read `~/Documents`, the pasteboard
and a Keychain item, and a jar keeps its PID across its own upgrade.

---

## 1b. psmux — a multiplexer, not a manager (does not move the thesis)

[psmux](https://github.com/psmux/psmux) markets itself as **"the native Windows
tmux. Born in PowerShell, made in Rust."** It is a faithful tmux clone for
Windows (ConPTY, reads `.tmux.conf`, 83 tmux commands, themes, session
persistence) — for people who want tmux without WSL. Its one agent-adjacent
feature: when **Claude Code** spawns teammate agents inside a psmux session,
they render in **separate panes** instead of in-process. No file manager, no
MCP, no git awareness, no context-sharing, no agent status/notifications.

**It does not alter spyc's thesis** — it's a different *layer* on a different
*platform*, missing exactly what spyc *is*:

| | psmux | spyc |
|---|---|---|
| Core | terminal multiplexer (host many shells) | keyboard-driven **file commander** |
| Agent value | *hosts* agent panes (paning) | agent **sees your context** via MCP (cursor / picks / git / worktrees) |
| Platform | Windows-native (anti-WSL) | macOS / Linux (WSL-only on Windows) |
| Moat | tmux fidelity | *the file commander is the noun the agent operates on* |

The only overlap — **hosting an agent in a pane** — is the one thing spyc
explicitly does *not* try to win. spyc's embedded pane is a dogfooding vehicle,
not the product; multiplexing is commoditized (tmux, wezterm, psmux, and Claude
Code's own `teammateMode`). spyc's bet is orthogonal: not "run more agent
panes," but "the one agent you're pairing with operates on your live working
tree without you describing it." A psmux user could still want that bridge; you
could even run spyc's agent pane *inside* psmux. Complementary layers.

**What it signals (reinforcement, not a pivot):**
- **"Agents in panes" is now a trend** (psmux + Claude Code teammate-mode). That
  *validates* spyc's direction and confirms the multiplexer layer is being
  commoditized — so the guardrail holds: **don't over-invest in pane/multiplexer
  features; the differentiator is the MCP context bridge + agent-awareness.**
  (Same conclusion the charter reached parking P2 orchestration to "primitives
  only, no auto-spawn.")
- **Windows is a real gap** psmux fills natively while spyc stays WSL-only —
  reinforces, doesn't threaten, spyc's platform positioning.

**Minor compatibility note:** Claude Code's teammate feature spawns teammates
into the *host multiplexer* (tmux/iterm2). Running multi-agent Claude Code
*inside spyc's pane* (which isn't tmux) falls back to in-process — teammates
won't get their own panes. Not a thesis issue, but a "known interaction" if spyc
is ever marketed for multi-agent work: spyc is single-pair-agent-focused by
design; the teammate grid is the multiplexer's job (grid multiplexer is
explicitly out of scope per the charter).

---

## 1c. claude-code-ide.el — the Emacs convergence (validates the shape, not a threat)

The recurring joke when showing spyc around: *"aren't you just recreating
Emacs?"* Worth taking seriously for a minute, because the Emacs ecosystem has in
fact converged on something architecturally close —
**[claude-code-ide.el](https://github.com/manzaltu/claude-code-ide.el)** (1.6k★,
109 forks, active). It:

- Runs Claude Code in a **hosted terminal pane** inside Emacs (vterm / eat /
  ghostty backend) — the same "agent lives in a pane" shape as spyc.
- Bridges via **MCP, bidirectionally** — and critically, **pushes live context
  to Claude automatically**, without the user re-describing state: current
  file, selection, buffer diagnostics (Flycheck/Flymake), project info. That is
  spyc's entire thesis, restated with Emacs as the host instead of a file
  commander.
- Exposes Emacs-native tools back to Claude (`xref-find-references`,
  tree-sitter info, `imenu` symbols, project metadata) and lets Claude execute
  Elisp directly via an `executeCode` tool.

A second, differently-shaped project — **emacs-claude-agent** — skips the
terminal pane entirely: a chat-buffer agent with a tool registry that includes
an `emacs-dired` tool (file ops, pattern search) alongside git/shell/project
tools. Structurally that's "an agent that can drive dired," closer to a
tool-calling assistant than a file-commander-with-a-guest-agent. The more
common Emacs pattern (`aider.el`, `gptel`, `ai-code-interface.el`) is simpler
still: mark files in dired, manually add them to the agent's context — a
push-button action, not a live bridge.

**Read on this: validation, not a scoop.** Two independent lineages — a
40-year-old Lisp editor and a from-scratch Rust TUI — arrived at the same three
primitives for agent integration: **(1)** host the agent in a pane, **(2)** a
context bridge that pushes state to the agent automatically, **(3)** let the
agent act back on the host. That convergence is evidence the shape is right,
not evidence spyc is redundant.

**Where it actually diverges — the substance of the rebuttal:** in every Emacs
variant, **the editor/buffer is the noun and the agent bolts onto it**; dired is
a mode you visit, not the persistent driving interface, and vi-style modal
navigation is a separate package (`evil-mode`) layered on top of decades of
editor-first defaults. spyc inverts the centre of gravity —
*"the file commander is the noun the agent operates on"* — the file commander
is primary, an editor is optional-to-absent, and vi-modal navigation is the
whole interaction model from the start, not a retrofit. Recreating spyc in
Emacs means layering `evil-mode` + `claude-code-ide.el` + a from-scratch
dired-as-primary-UI + a custom activity/notification system on top of an
editor whose entire ideology is "everything is a buffer" — which is to say,
you'd end up writing spyc, in Emacs Lisp, fighting the host's bones the whole
way. It's the 30-year-old joke — *"Emacs: a great operating system, lacking
only a decent editor"* — taken seriously and built on purpose, in Rust,
without the Lisp tax.

---

## 1d. Yazi — the file-manager lane (adjacent axis, not agent-competitive)

The sections above cover the *agent-manager* lane. spyc also lives in a second
lane — the **TUI file commander** — and its closest neighbour there is
**[Yazi](https://github.com/sxyazi/yazi)** (~41.3k★ as of 2026-08-12, Rust; latest
stable **still v26.5.6 / 2026-05-05** — re-verified 2026-08-12, so no significant
release since the 2026-05-28 pass despite the star growth — this
fold tracks *spyc-side* changes: Lua scripting, mermaid rendering, and
agent-awareness all shipped since). `ROADMAP.md` already cites Yazi as the
gold-standard "reputable, install-and-rely-on TUI tool" we benchmark launch
hygiene against, and carries four Yazi-inspired entries (bulk rename, cwd
export, visual-mode range pick, structured event stream). Yazi is **not in the
agent-manager game** — no MCP, no agent concept — so it doesn't move the wedge;
it sets the bar for the *file-manager half* of spyc's identity. spyc's one-line
distinction: a two-pane file commander whose distinguishing feature is a local
MCP socket the bottom-pane agent (Claude Code / Codex / Gemini) calls into —
**the file commander is the noun the agent operates on. Yazi is not in this
game.**

### Yazi's headline recent move: PR #4005 — drag and drop

Merged 2026-05-28 via **kitty's OSC 72 DnD protocol**: drag files out to other
apps, drop files in from external apps; kitty 0.47.0+ only (the only terminal
implementing OSC 72 today); exposes Lua-facing `rt.tty` queue/flush APIs + DnD
event bindings, ships a preset `dnd.lua` plugin (~50 files across
`yazi-tty`/`yazi-term`/`yazi-shim`/`yazi-scheduler`/`yazi-plugin`/`yazi-binding`/`yazi-actor`).

**Implication for spyc:** `ROADMAP.md`'s "drag and drop" entry predates the
OSC 72 spec and is stale in two ways — OSC 52 is *clipboard*, not DnD (it was a
placeholder); OSC 72 is the actual protocol but **kitty-only**, and spyc's macOS
users are predominantly iTerm2/Ghostty/Terminal.app, so the kitty-gated payoff is
small. Defer native DnD until ≥1 more terminal ships OSC 72; the path-paste
fallback is an independent, cheap win that can ship on its own.

### Feature-by-feature standing

Columns: **Yazi** = ships it; **spyc** = ships it / on roadmap / out of scope.
Roadmap pointers cite `ROADMAP.md` by file only (line numbers go stale fast).

**Core capabilities**

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Async I/O, multithreaded scheduler     | Yes     | Heavy work is off-thread (git-status walk, file ops, previews/git-view, fs-watch, pager streams, watcher-triggered listing refresh); the on-navigation `Listing::read` stays synchronous — background loading for 100K+ dirs is roadmapped, 50k-entry cap today |
| Image preview (kitty/iTerm2/sixel)     | Yes     | No *general* image preview, but **mermaid diagrams render as terminal-graphics images** in the pager (v1.58.11) |
| Code preview / syntax highlighting     | Yes     | Yes (tree-sitter, v1.50.61) |
| Markdown rendered preview              | No (?)  | Yes (v1.26.0); fenced `mermaid` blocks render as diagrams (v1.58.11) |
| Multi-tab                              | Yes     | Yes                                    |
| Trash bin                              | Yes (single tier) | Yes — two-tier: in-app **graveyard** (compressed, undo-able) cascading to system trash (`src/state/graveyard.rs`) |
| Archive extraction                     | Yes     | Not implemented                        |
| Bulk rename via `$EDITOR`              | Yes     | Roadmap                                |
| Visual-mode range select               | Yes     | Roadmap                                |
| Cwd export on quit                     | Yes (`y` wrapper) | Roadmap (Foundations queue)  |
| Drag and drop (OSC 72)                 | Yes (PR #4005) | Roadmap, stale — see above    |
| `fzf`/`fd`/`ripgrep`/`zoxide` integration | Yes  | `F` finder, `:grep`, frecency `J` (homegrown) |
| Mouse support                          | Yes     | Yes — **default on** (`[mouse] capture`): wheel scrolls whatever is under the pointer, left/middle/right buttons, drag-select in four surfaces, `:mouse on\|off\|auto` *(row corrected 2026-08-12 — the previous "explicit non-goal" predated the mouse campaign)* |

**Extensibility**

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Lua scripting / plugins                | Yes — plugins + package manager (BETA) | **Lua scripting shipped** (`map KEY lua <name>`, `init.lua` platform, `spyc.on` events, full-`Action` `spyc.action`; off-thread worker, `src/lua/`, v1.84–1.89). No plugin *package manager* (deliberate). |
| Theme system / "Flavors"               | Yes (BETA) | Themes in `.spycrc.toml` + nerd-font/mono toggle; no installable-theme package system |
| Custom previewers / fetchers           | Yes (Lua) | Not exposed (spyc's Lua drives nav/actions/reads, not previewers) |
| Keymap customization                   | Yes (`keymap.toml`) | Yes (`.spycrc.toml`)         |
| Package manager for plugins/themes     | Yes     | No — Lua *scripting*, not a plugin/theme package ecosystem |

**Automation / external integration**

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Event publish (`ya pub`)               | Yes     | **Explicit non-goal** — wider attack surface, off thesis |
| Event subscribe (`--local-events`/`--remote-events`) | Yes | **Partial** — `spyc.on(startup\|dir_changed\|project_changed\|agent_status)` Lua event hooks (in-process, v1.89); a subscriber socket on the MCP UDS stays roadmap |
| Cross-instance state distribution      | Yes ("Data Distribution Service") | Per-PID MCP socket; instances coexist but don't share state |
| MCP server (agent-callable)            | **No**  | **Yes — core thesis** |
| Virtual filesystem for remote files    | Yes     | Out of scope                           |

**Distribution / hygiene** (all spyc entries are the 2.0 "Launch plan")

| Capability                             | Yazi    | spyc                                   |
|----------------------------------------|---------|----------------------------------------|
| Pre-built binaries on tagged release   | Yes     | Roadmap for 2.0  |
| Homebrew tap                           | Yes     | Roadmap for 2.0  |
| Signed artifacts                       | Partial | Minisign roadmap |
| Docs site                              | Yes (yazi-rs.github.io) | Single-file `*.md` — deferred |
| Migration page from peer tools         | Yes (per-tool keymap tables) | Roadmap |
| GitHub presence                        | Yes (~39.9k★) | Private `Tripstack-Corp/spyc` (dev + CI on GitHub); goes public at the 2.0 launch |

### Where Yazi clearly leads

1. **Image preview.** Yazi treats it as a headline feature with multiple
   protocols; spyc has none (mermaid aside). A real gap for image-heavy users —
   acknowledge it plainly in the eventual migration page.
2. **Plugin ecosystem.** Yazi's Lua plugins + package manager mean third parties
   ship previewers, fetchers, themes. spyc's non-goal stance is a deliberate
   trade — frame the *value of not having* a plugin API (single-binary
   stability, no plugin-API churn).
3. **Mass.** ~39.9k★ vs. our pre-launch numbers. Not a feature, but it changes
   the "is this safe to install?" calculus — the 2.0 launch-hygiene pass is the
   response.
4. **Drag and drop (as of today).** kitty-only and Lua-gated, but they're first
   in this corner of the design space.

### Where spyc clearly leads

1. **MCP bridge.** Yazi's automation story is `ya pub` / event streams into
   custom shell scripts; spyc speaks MCP — the protocol Claude Code / Codex
   already speak. No glue code on the user's side.
2. **Two-pane agent pairing as a first-class layout** (Yazi approximates it via
   plugins; spyc ships it as the default UX).
3. **Picks / inventory as a structured selection model** the agent reads via
   `get_spyc_context` — selection becomes a data structure the agent acts on,
   not just highlighted rows.
4. **Session save/restore for both Claude and Codex** — resume a spyc and the
   agent panes resume too. Out of Yazi's scope by design.
5. **Git-aware listings + frecency `J`** as built-ins (Yazi gets them via
   plugins / external tools).
6. **Two-tier delete (graveyard → system trash)** — compressed, undo-able from
   inside spyc (`p`/`P`), FIFO-cascading to trash at a cap. "I deleted the wrong
   thing" is one keystroke from recovery with no Finder context switch.
7. **Live agent-status awareness** — per-pane working/blocked/done dot from an
   MCP/hook self-report channel + desktop notifications on the transition. Yazi
   has no agent concept at all. Charter `docs/archive/AGENT_AWARENESS_PLAN.md`.

### Where we deliberately differ

- **Plugin *package ecosystem*.** spyc shipped Lua *scripting* — but not a
  plugin *marketplace* like Yazi's. The extensibility surface is in-process
  scripting + the MCP bridge, not a third-party plugin API to version.
- ~~**Mouse beyond current** — non-goal; keyboard-first by thesis.~~ **No longer a
  non-goal** (corrected 2026-08-12): real mouse reporting shipped and is *default
  on* — wheel, buttons, drag-select, `:mouse` controls. Keyboard-first remains the
  thesis (every mouse action has a keyboard path), but "mouse is a non-goal" is a
  stale claim. `ROADMAP.md`'s non-goal entry and `DESIGN.md`'s "mouse is a
  courtesy" line were corrected in the same pass — the surviving non-goal is a
  mouse-**first** UI, not mouse support.
- **Event publishing (`ya pub` equivalent)** — non-goal; the consumer ecosystem
  we care about is agent-flavoured, not a generic automation bus, and accepting
  arbitrary publishes from anywhere on the box isn't worth the attack surface.
- **Virtual filesystem for remote files** — out of scope; ssh + local mount is
  the supported workflow.
- **Localization** — English-only by stated non-goal.

### Recommendations (Yazi-specific)

1. **Update `ROADMAP.md` (drag and drop):** replace OSC 52 with OSC 72, cite
   Yazi PR #4005, note it's kitty-only today and defer until ≥1 more terminal
   adopts OSC 72; keep the path-paste fallback as an independent cheap win.
2. **Add an "image preview" row to the migration page** with honest framing:
   "Yazi has it; spyc doesn't; if you live in image-heavy directories, Yazi may
   suit you better." Hiding the gap burns trust faster than naming it.
3. **Lead the migration page's differentiator paragraph with MCP/Claude
   pairing**, then picks-as-data-structure, then session save/restore — the
   three things Yazi cannot match without changing what it is.
4. **Extensibility stays scripting + MCP, not a plugin marketplace.**
5. **Re-run this fold** when Yazi cuts its next significant release or a second
   terminal adopts OSC 72 (whichever comes first). The four Yazi-inspired
   `ROADMAP.md` entries stay as the per-feature design notes; this section is
   the synoptic view.

---

## 1e. lf — the delegation-lane minimalist (and the lane's only external control surface)

[lf](https://github.com/gokcehan/lf) ("list files") — a Go terminal file manager
with, in its own words, *"a heavy inspiration from `ranger`"*. MIT, **9,459★** /
374 forks, created 2016-08-13, **1,574 commits**, latest release **r42
(2026-07-31)**, 57 open issues / 25 open PRs. Counts verified 2026-08-12 via the
GitHub API; the feature surface below is read from lf's own `doc.md` (2,309 lines)
and `CHANGELOG.md` at master.

lf is emphatically **not** an agent tool — a grep for `mcp|llm|AI|claude|agent`
across `doc.md` + `CHANGELOG.md` returns **zero hits**. It earns a section anyway
for two reasons the Yazi fold doesn't cover: it is the only tool in the
file-manager lane that already ships an external **read+write control surface**,
and its explicit **Non-Features** list is the precise philosophical inverse of
spyc — which makes it the cleanest available argument for *why* spyc integrates
instead of delegating.

### The governance story: it survived its founder going quiet

The most transferable fact about lf has nothing to do with features.
**gokcehan's last commit was 2024-03-31** — zero commits in the past 12 months —
while the repo took **333 commits since 2025-08-01** and shipped r42 twelve days
ago. Day-to-day maintenance sits with collaborators (joelim-work 306 commits,
CatsDeservePets 110, valoq 49), releases are cut by `github-actions[bot]`, and
issues get collaborator answers within days.

That is a useful correction to how this doc has been reading bus-factor risk. §1
dings supacode and herdr for being single-maintainer projects; lf shows the risk
isn't *"one maintainer"* — it's *"no succession path"*. lf still carries its
founder's name, but an in-repo `CONTRIBUTING.md`, commit rights handed to two
active contributors, and CI-cut releases were enough to keep it shipping through a
two-year founder absence. **spyc is a single-developer project with none of those
three.** Cheap insurance, and it belongs in launch hygiene rather than the someday
pile.

*(Coincidence worth noting so nobody "corrects" it later: lf's 1,574 commits is the
same figure as supacode's in §1. Both verified independently; lf's via the API's
`Link: rel="last"` page count.)*

### `lf -remote` — the closest analogue to spyc's MCP bridge in this lane

lf is **server/client**: clients connect to a server on startup (`--single` opts
out), and any process can drive a running instance.

| Surface | What it does |
|---|---|
| `lf -remote 'send [id] <command>'` | run any lf command in one client or all — **write** |
| `lf -remote "query $id <type>"` | dump `maps`, `nmaps`, `vmaps`, `cmaps`, `cmds`, `jumps`, `history`, `files` — **read** |
| `lf -remote 'list' \| 'quit' \| 'quit!'` | enumerate clients; shut the server down |
| `-print-selection` · `-print-last-dir` · `-last-dir-path` · `-command` | one-shot use as a file picker / cwd exporter for a wrapper script |

That is a bidirectional surface, and Yazi has no equivalent (`ya pub` is an event
bus, not a state read). **An agent could drive lf today** — a thin MCP shim over
`lf -remote` is roughly a weekend's work, and it is the cheapest path anyone has
into spyc's lane. Better to name it plainly here than to discover it later.

Why MCP still wins, specifically:

- **Discovery.** MCP tools are self-describing; Claude Code and Codex enumerate
  them from `initialize` with zero user setup. `-remote` is a shell-string
  vocabulary the *user* must teach the agent, per project, forever.
- **Types.** `query` returns pager-shaped text meant for a human —
  `cmd maps $lf -remote "query $id maps" | $PAGER` is the documented usage. spyc
  returns structured results the agent consumes without a scraper.
- **The wrong nouns.** `query` exposes keymaps, command definitions, the jump
  list, history and the file list. It cannot answer *where is the cursor*, *what
  is picked*, *what is the git state*, *which worktree*, *what is `PROJECT_HOME`* —
  the questions `get_spyc_context` exists to answer. lf's surface is built to
  **synchronize lf instances**, not to ground an outside reader in a human's view.
- **No thesis.** Zero agent/MCP/LLM mentions anywhere in its docs. The primitive
  exists; the intent doesn't.

**Moat read:** the socket was never the moat — the *integrated* surface behind it
is (git gutter, worktree lifecycle, review loop, picks semantics, agent status). An
MCP-shimmed lf would give an agent a cursor it can move and a file list it can
read. It would not give it a review loop.

### Non-Features: delegation vs integration — the actual strategic core

lf's README lists three **Non-Features**, verbatim:

> "Tabs or windows (better handled by window manager or terminal multiplexer)
> - Builtin pager/editor (better handled by your pager/editor of choice)
> - Builtin commands for file operations (better handled by the underlying shell tools)"

All three are things spyc deliberately **has**: pane tabs plus a second commander,
an in-app pager (ANSI / hex / syntax / markdown / mermaid / diff), and built-in
file ops with a graveyard. Read as a design disagreement, lf is right on classical
Unix grounds and spyc looks like scope creep. Read against the thesis, it inverts —
and this is the sharpest way to state spyc's position anywhere in this document:

> **Every delegation boundary is state that leaves the file manager's model, and a
> context bridge can only expose what the model knows.** Hand the pager to
> `$PAGER` and no bridge can tell an agent what the user is reading. Hand file ops
> to `cp` and there is no operation to report, undo, or scope-claim. Hand tabs to
> tmux and "which agent needs you" belongs to a process spyc doesn't own.

spyc's integration is therefore not feature-maximalism — it is the **precondition**
for the MCP bridge. lf's Non-Features are precisely the seams where an agent bridge
goes blind. It also pays off defensively: because spyc reviews in its own pager, it
structurally avoids herdr's *"`less`/`man` unusable inside panes"* bug class
([#816](https://github.com/ogulcancelik/herdr/issues/816), §1a).

**One precision note, since lf's README overstates it:** the third non-feature has
drifted from lf's own reference. `doc.md` documents a built-in copy/move — a custom
`paste` command is *"called when it is defined instead of the built-in
implementation"* — so lf's real position is "built-in ops, overridable by shell",
not "no built-in ops". `delete` is genuinely unbound by default, and deliberately:
*"By default, lf does not assign `delete` command to a key to protect new users."*
No trash tier either way.

### Feature standing (only where they meaningfully differ)

| Capability | lf | spyc |
|---|---|---|
| Inline image preview | **Yes — sixel, on by default** (the opt-in `sixel` option was *removed* as no longer required, CHANGELOG #2109); previewer-produced, cached in memory | No inline preview; full-screen **view** of PNG/JPEG/GIF/WebP by magic bytes, plus mermaid diagrams rendered as images |
| Multi-column layout | `ratios` (default `1:2:3`) — ranger-style parent/current/preview | vsplit preview + optional second commander (`^s`) — a different shape, not a port |
| Tabs | **Non-goal** (delegated to the multiplexer) | Pane tabs |
| In-app pager | **Non-goal** (delegated to `$PAGER`) | Yes — and load-bearing, see above |
| Archive browsing | **No — [#170](https://github.com/gokcehan/lf/issues/170) open since 2019-05-22** | Shipped — a mount is an *index, not a directory* (`src/archive/`) |
| Trash / undo | None; `delete` unbound by default | Two-tier graveyard → system trash, `p`/`P` restore, `:undo` |
| Bulk rename | Via an external tool (users reach for `edir`) | Roadmap |
| Cwd export on quit | **Yes** — `-print-last-dir` / `-last-dir-path` + `lfcd` wrappers | Roadmap (post-2.0 papercut queue) |
| Selection → outside consumer | `-print-selection` → a script's stdout | Picks → an **agent**, via `get_spyc_context` |
| External control surface | `-remote send`/`query`/`list` — untyped text | MCP — typed, discoverable, agent-native |
| Hook / event surface | **9 hooks**: `on-init`, `on-cd`, `pre-cd`, `on-load`, `on-select`, `on-redraw`, `on-focus-gained`, `on-focus-lost`, `on-quit` | 4 Lua events: `spyc.on(startup\|dir_changed\|project_changed\|agent_status)` |
| Mouse | `mouse` bool, **default false** | **Default on**; wheel + buttons + drag-select |
| Config model | `lfrc` — a shell-command DSL (`cmd`, `map`, and `$`/`&`/`%`/`!` command types) | `.spycrc.toml` + Lua scripting |
| Windows | **Native** | WSL only |
| Agent / MCP | **None** | Core thesis |

### Where lf leads

1. **Windows-native**, which spyc is not — and a documented reason people pick it:
   > "Unfortunately nnn and Ranger don't work on Windows … edit: Looks like lf
   > works on Windows" — rahen,
   > [HN](https://news.ycombinator.com/item?id=32436331)
2. **Hook surface breadth** — nine events to spyc's four. `on-quit`, `on-select`
   and focus-gained/lost have no spyc equivalent. Cheap to steal; see below.
3. **Sixel previews on by default**, where spyc has no inline preview at all.
4. **Startup and footprint**, consistently the user framing:
   > "It's a lot faster in all aspects, has mostly the same features and is pretty
   > much a standalone binary." — thworp,
   > [HN](https://news.ycombinator.com/item?id=40298792)
   >
   > "Then learned about lf, a ranger clone written in go, which is much faster.
   > That is what I use now." — 29athrowaway,
   > [HN](https://news.ycombinator.com/item?id=25127212)
5. **Proven succession** (above) — something spyc has not demonstrated.

### Where spyc leads

Archive browsing (lf's own seven-year-old open request), the in-process review
loop, the graveyard, worktree lifecycle + git-status gutter, agent-status
awareness, and the MCP thesis. Against lf the delta is *wider* than against Yazi:
lf declines by design most of what spyc integrates, so the comparison is a
disagreement about scope rather than a feature gap either side is racing to close.

### Mindshare: lf is being displaced by Yazi in the very threads that recommend it

Worth tracking, because it runs on the same lever §5 identifies. lf's discovery is
organic recommendation inside adjacent shell-workflow threads — which is exactly
where the lead for this section came from ("A shell exclamation mark is not for
yelling. Be lazy", 2026-08-06):

> "If you really want to be lazy, use a terminal file manager (I prefer lf) it
> helps avoiding the cd && ls dance. That way, your history only contains commands
> you actually would want to rerun." — RMPR,
> [HN](https://news.ycombinator.com/item?id=49268693)

But in threads where lf gets named, Yazi is increasingly the reply:

> "> Also lf. … Check out yazi, its the nicest TUI file manager I have used" —
> ac29, [HN](https://news.ycombinator.com/item?id=43419584)
>
> "my favorite is yazi since it has great preview capabilities out of the box and
> **requires zero config**, but other alternatives are nnn, ranger, walk and lf."
> — yuvadam, [HN](https://news.ycombinator.com/item?id=45272749)

**"Requires zero config" is the knock, and it is the actionable one.** lf's ethos —
*"Extendable and configurable with shell commands"* — means a new user wires up a
previewer before the tool feels good, and it visibly costs lf recommendations to a
peer that works on first run. spyc's shipped defaults + chord-hint discovery are
the right instinct; **protect first-run quality as a launch requirement, not a
polish item.** The counter-voice is real and also verified — minimalism is a
feature to some users:

> "This looks neat, but has a lot going on. I really like how minimalist yet
> extensible lf is and just use edir to rename files in bulk." — monopoliessuck,
> on the superfile thread,
> [HN](https://news.ycombinator.com/item?id=40323990)

### The rest of the lane, in one line

So the "what about X?" question doesn't stay open. Star counts verified 2026-08-12:
**superfile** 22.5k★ (Go), **nnn** 21.8k★ (C), **ranger** 17.3k★ (Python — the
ancestor), **broot** 12.9k★ (Rust, tree-oriented), **lf** 9.5k★, **joshuto** 3.7k★
(Rust), **walk** 3.6k★ (Go, last pushed 2026-01-06). Yazi (41.3k★) leads the lane
on polish; lf leads it on external control; **none of them ship an agent bridge.**
The file-manager lane is crowded and mature, which is exactly why spyc's wedge is
the agent axis (§4) and not file-manager feature parity.

### Recommendations (lf-specific)

1. **Steal the hook vocabulary.** `on-quit`, `on-select`, `on-focus-gained` /
   `on-focus-lost` are cheap additions to `spyc.on`, and lf has already proven the
   naming. Focus events pair naturally with agent-status ("the user looked away"
   is a meaningful input to notification gating).
2. **Promote cwd-export out of the papercut bucket.** Both peers ship it (Yazi's
   `y` wrapper, lf's `-print-last-dir`) and it is the single most-cited lf
   integration in user voices:
   > "I have it integrated into zsh so the current directory is whatever dir I was
   > in when exiting lf." — nvllsvm,
   > [HN](https://news.ycombinator.com/item?id=41797442)
3. **Do not build a `-remote`-style generic socket.** Consistent with the `ya pub`
   non-goal in §1d: MCP is the same surface with discovery and types, and a second
   untyped control plane is attack surface for no thesis gain.
4. **Add lf to the migration page beside Yazi.** The honest pitch to an lf user:
   *keep* vi keys and a single static binary; *gain* worktrees, review, graveyard,
   archive browsing and the agent bridge; *give up* Windows-native and inline sixel
   previews.
5. **Fix the bus factor.** lf is the working model — CONTRIBUTING in-repo, a second
   committer, CI-cut releases. Fold into launch hygiene.
6. **Re-run this section** when lf cuts r43, or the moment anyone publishes an MCP
   shim over `lf -remote`. That shim is the entry vector into spyc's lane, and it
   would show up on GitHub well before it shows up in an HN thread.

---

## 1f. The session layer — Superlogical and zmx (2026-09-04)

A second wave forming under the manager category: not agent managers at all,
but the **session layer** those managers sit on. Recorded here because it is
the closest thing to a structural challenge spyc has, and because it sharpens
the thesis by contrast rather than by overlap.

> **Provenance.** Unlike §1a–§1e, this section was not produced by the mine-and-
> verify pass described in the Method note. It records the facts as supplied in
> the strategy brief that prompted it — launch date, people, backers, licence
> basis, shipping status, and stated architecture. Nothing here is a fetched
> quote, and no claim is made about either project's unshipped internals. Apply
> the document's normal standard when either ships something to read.

**[Superlogical](https://superlogical.com)** launched **2026-07-29** — Mitchell
Hashimoto's new company, founded with Jack Pearkes, Alasdair Monk and Hector
Simpson, backed by Notable Capital and Amplify Partners. The stated aim is a
**server-side terminal multiplexer** built on MIT-licensed **libghostty** — "the
multiplexer for all work." As of 2026-09-04 it is **waitlist only; nothing has
shipped**, so there is no surface to evaluate and none is guessed at here. (Rex
has shipped since: see the update below.)

**[zmx](https://github.com/neurosnap/zmx)** (Zig) shipped the unbundled form of
what tmux's persistence actually is: a **daemon per session** over a unix
socket, passthrough to the PTY, with **libghostty-vt as a shadow state machine**
used only to rehydrate a client on reattach. Deliberately **no windows, no tabs,
no splits** — persistence without the multiplexer wrapped around it.

**Why this does not move the thesis — and what it confirms.** Both share a
*screen* with the agent: cells, bytes, scrollback to scrape. spyc shares the
*working set* — cursor, picks, inventory, filter, branch, worktree — over MCP,
as state that already means something. A better multiplexer underneath spyc is
not a competitor to that; it is a better floor.

Where it does touch the roadmap is durability. zmx is the useful proof that the
persistence half is separable from the multiplexer half, which is the shape
spyc's 3.0 horizon takes: one headless process, one attached client, no
mirroring and no protocol ambitions (see ROADMAP.md). The funded, general-purpose
version of that category is Superlogical's fight, and ROADMAP.md's non-goals now
say so explicitly.

**Watch conditions.** Superlogical shipping anything at all — the first release
is the first evaluable fact. zmx growing a context or agent-integration surface,
which would move it out of the session layer and into this category.

### Update (2026-11-03): Rex is in beta, and its status escape spread

This update is on the document's normal standard: Superlogical's own pages and
docs fetched, each adoption checked in that project's repository or changelog,
and quotes re-fetched from HN's Firebase item API.

- **Rex has shipped as a public beta.** Superlogical opened testing on
  **2026-10-05**, sending invites in waves to its mailing list
  ([update](https://www.superlogical.com/updates/public-testing-beginning)). Rex
  is "a drop-in replacement for whichever terminal you use today": a native
  terminal plus servers it connects to, with persistent sessions, remote
  connections and program status. Testers get the macOS app and the Linux and
  FreeBSD servers; the Linux stable channel has no tagged release yet. It needs
  no account and is **closed source**: the `superlogical` GitHub organization has
  no public repositories, no licence is published, and pricing is unannounced.
- **Its agent surface is screen-level.** `rex skill setup` installs a skill for
  Claude Code, Codex, OpenCode and Pi, plus a session-start hook. Through them an
  agent opens tabs, splits panes, reads a terminal's screen and drives connected
  Rex apps
  ([docs](https://www.superlogical.com/rex/docs/automate/agent-skill.md)).
- **OSC 7501 is the part that reaches spyc.** Superlogical's Program Status
  Protocol ([spec](https://www.superlogical.com/rex/docs/build/program-status),
  revision 0.4, 2026-10-10) is one escape sequence by which a program says it is
  idle, working, blocked, done or failed. Within a week it was in libghostty-vt
  ([ghostty#14560](https://github.com/ghostty-org/ghostty/pull/14560)), in
  **Claude Code 2.1.295** ("terminals that implement it can show whether Claude
  Code is working, waiting on you, or done") and in **Codex**
  ([openai/codex#52725](https://github.com/openai/codex/pull/52725)); bubbletea,
  libvaxis, psmux and tuios followed. Claude Code reports only to a terminal that
  answers its `OSC 7501 ; ?` probe. spyc's pinned libghostty-vt parses the
  reports, and since #927 spyc keeps them as each tab's dot (a shell tab's
  included) and answers the probe.
- **zmx is unchanged in kind.** v0.8.1 (2026-09-05), 2.3k★. The forty commits
  since add OpenBSD, a frozen IPC protocol, `history --screen` and a docs site;
  none is agent-related, and its README still rules out windows, tabs and splits.

Users are trying it, and comparing it with the agent multiplexers:

> "As a first-party remote solution, I've been playing with the beta version of
> Rex ( https://www.superlogical.com ) and its remote access is pretty slick!" —
> benjuntilla, [HN](https://news.ycombinator.com/item?id=50270714)

> "In its current incarnation, superlogical is exactly the same as the new
> herdr, with the same gaps. A TUI does not appear in their backlog either. They
> are a native app." — threecheese,
> [HN](https://news.ycombinator.com/item?id=50310453)

**What it means for spyc.** The first watch condition is met, and the thesis
holds: Rex shares a screen with the agent, spyc shares the working set. The new
fact is OSC 7501. The agents now report their own status in-band to any terminal
that asks, so for spyc it is a second self-report channel beside its hooks, one
that needs no wiring and also lights shell tabs running any program that speaks
it. Next to watch: Rex's licence and price at its first stable release.

### Update (2026-12-21): boards built on Rex

Two things built on Rex show where users take its status: a board of every
agent, and a set of extensions. Neither is Superlogical's.

- **A "mission control" board.** A Rex user posted one on r/Ghostty
  ([thread](https://www.reddit.com/r/Ghostty/comments/1yojhoy/rex_i_made_a_board_that_shows_which_of_my_coding/),
  about 2026-12-19, 62 points), written in Python with Textual and not
  published. One tab groups every agent: **needs you** (a permission, a
  question, an error, or a finished turn not yet looked at), **working** (with
  background shells and helpers, and a parallel run's "0/3 merged"), **quiet**
  (finished and seen), a small **planned / done** task list, and an **activity**
  timeline. Enter goes to the agent; `s` marks it seen, `<` puts it off for
  later. Its status comes only from OSC 7501, read through
  `rex events --all --json`, with a full refresh every 15 seconds.
- **raptorpack** ([repo](https://github.com/evgeny-golubev/raptorpack), MIT,
  93★, created 2026-10-31, v2.0.0-beta.4 on 2026-12-21; Lua) is a set of Rex
  extensions: a sidecar pane per tab with its agents, the files they changed and
  the user's Google Tasks or Reminders; a "crab pond" strip with every agent,
  subagent, background job and program as a pixel crab, servers with their
  ports; `rex-resume`, which restarts Codex, agy, Pi, OpenCode, Cursor and nvim
  after a restart; and `rex-flow`, where one agent starts another in a pane you
  can watch and a tab's agents talk in a chat that is typed into an idle agent's
  pane. An Agent Dashboard float lists every agent by tab, the ones that need
  you first.

The thread's comments place the board in the category:

> "Any agent that finished its turn stays under "Needs you" until I've looked at
> it, so plaintext questions show up there too. The tradeoff is that a plaintext
> question looks the same as "finished, your move", while permission prompts and
> ask tool questions show as blocked." — Honest-Sorbet4847, the board's author

> "genuine question - why? I have this in herdr as well, obviously, because as
> you said in another comment you just build whatever you want and i guess we
> wanted the same "mission control" view :p" — tomgis

> "Looks rly nice! The industry is rly loving the email inbox method for
> managing agents." — JhinRamen

**What it means for spyc.** A board of every agent, grouped by what it needs, is
now expected: a herdr user says herdr has one, iTerm2 has its Cockpit (§1j), and
Rex users build their own. spyc has the order and the data (`Space !`) but not
the board; §3, need 2, lists what to take, filed as #2424 to #2429.

---

## 1g. tuios — a multiplexer that grew an agent inbox (2026-11-03)

[tuios](https://github.com/Gaurav-Gosain/tuios) — *"a terminal window manager
that knows what your agents are doing."* Go on Bubble Tea v2, **MIT**, created
2025-09-06, **6,322★ / 294 forks** (2026-11-03), v0.12.1 (2026-10-31). A
**client/daemon** multiplexer: floating windows plus BSP, master-stack and
scrolling-column tiling, nine workspaces, a session rail, a command palette, a
browser client (`tuios-web`), an embedded SSH server (`tuios ssh`) and phone
pairing. Its terminal engine is its own pure-Go `vt`, with libghostty-vt behind a
build tag. It names herdr as its closest twin and has absorbed it: tuios answers
herdr's socket API and runs herdr plugins unchanged.

**Scale is the story.** About 5,900 commits, 5,200 of them by its maintainer and
**2,685 in October 2026 alone**; 77 contributors; 16 releases between 27 September
and 31 October, none of them a release candidate. The tree holds about 650k
lines of Go plus 390k of tests (`wc -l`, 2026-10-31): a million lines in fourteen
months, which reads as agent throughput.

> **Provenance.** The document's standard, applied to a project that publishes
> its docs as Markdown: every tuios.dev docs page fetched as `.md` and read whole,
> the source read at `b06b404` (2026-10-31), counts from the GitHub API
> (2026-10-31 and 2026-11-03), issue text from `gh issue view`, and HN items from
> the Firebase item API for author and timestamp. Mechanisms below are as the
> source implements them, not as the marketing states them.

### What users actually say (verified)

Outside GitHub the footprint is almost nil, the shape herdr had in June. Its
Show HN scored **5 points, 0 comments**
([45641331](https://news.ycombinator.com/item?id=45641331), 2025-10-20), and the
one substantive HN mention dismisses its mouse-first windows:

> "Looking at tuios, using a mouse in a TUI completely defeats its purpose, for
> me personally." — the_gipsy, [HN](https://news.ycombinator.com/item?id=49972214)

The real voice is its issue tracker, and it sorts into the breadth-versus-depth
trade this review keeps predicting:

- **Regressions on first contact.** "This is my onboarding experience so I am
  immediately put off. … Didn't have this issue in herdr" — Soleone, on rapid
  cursor blinking while idle,
  [#1140](https://github.com/Gaurav-Gosain/tuios/issues/1140).
- **Noise shipped as a feature.** "I find the notifications distracting and
  annoying in most cases. Unless there's a problem, I don't really want a
  popup." — adamcstephens,
  [#1361](https://github.com/Gaurav-Gosain/tuios/issues/1361). The maintainer's
  reply: "notifications and logs are kind of a development artifact that stuck
  around as it let me iterate extremely fast".
- **Shelled git costs data.** `tuios review` ran `git add --all` on a temporary
  index; git-lfs's clean filter copied untracked LFS-pattern files on every
  review, and a killed run kept its partial copies until they "filled 258 GB"
  ([#1078](https://github.com/Gaurav-Gosain/tuios/issues/1078)). spyc's
  in-process gix (`no_subprocess_git_in_production`) has no such path.
- **Scrape rules still break.** An `AskUserQuestion` form went unread when Claude
  Code drew a titled rule under it
  ([#1272](https://github.com/Gaurav-Gosain/tuios/issues/1272)): herdr's #671
  class, in a tool that ranks scraping near last.
- **Many-agent users are real.** "I run 8–12 Claude Code panes in one session" —
  zoneblaze, asking for agent rows labelled by the pane's own title
  ([#1384](https://github.com/Gaurav-Gosain/tuios/issues/1384)).

### What it ships for agents, and how

- **Status ranked by source, self-report first.** One claim per pane, and a
  source may overwrite only a claim ranked at or below its own: the agent's own
  report (hooks, `set-agent-state`), then the program's OSC 7501 report, Claude's
  transcript, other escape sequences (OSC 9;4 progress, the title), screen rules,
  the foreground process (polled every two seconds), and last a 30-second stall
  timer. A blocking screen match may borrow over a stale `working` claim. This
  is the design §1a told spyc to build, and tuios built it too.
- **One Inbox that answers prompts.** It presses the answer keys into the pane
  from per-agent manifests, re-reading the prompt first. Opt-in per harness, it
  instead **holds** a permission request inside Claude Code's (or opencode's,
  Kilo's, Qwen Code's) hook until you answer. Only a request that fits on one
  line is held, such as a shell command or a file read; risky ones (`rm -rf`, a
  force push, a write outside the worktree) take a second press, and the answer
  keys do nothing until the item has been on screen, unchanged, for 0.4 seconds.
- **Review that talks back.** A diff of the worktree against its base, with hunk
  staging and notes on lines or hunks; the notes go to the agent as one message,
  typed when it is at rest.
- **Fan-out, checkpoints, ship.** One prompt to several agents in their own
  worktrees, with `fan compare` and `fan verify`; per-turn checkpoints committed
  to `refs/tuios/checkpoints/…`; `ship` commits, merges, pushes and opens a pull
  request from an agent's worktree under your own git identity.
- **Agents and scripts drive it.** A JSON control protocol of 115 verbs with
  blocking `wait-for` and an event stream; `tuios mcp`, read-only and scoped to
  its own session unless started with `--write`; a tmux shim that gives Claude
  Code's agent teams real panes; and herdr's socket API.
- **It paid for the surface.**
  [GHSA-78rj-pghh-vh42](https://github.com/Gaurav-Gosain/tuios/security/advisories/GHSA-78rj-pghh-vh42),
  fixed in v0.11.0: `set-agent-state` let one pane answer another agent's prompt.
  Typing into agents brought grants, nonces and an advisory. spyc's MCP has no
  tool that types into a pane or answers a prompt.

### The daemon, measured against `-r`

The daemon owns every PTY, so detaching costs nothing, several clients can
attach, and an SSH drop loses nothing. But any daemon stop (an upgrade, a crash,
a reboot, `restart-server`) ends every program. What comes back is the layout,
each pane's working directory, the last 1,000 styled lines of each pane's
scrollback under a "restored" divider, and by default an Inbox row offering to
resume each agent's conversation (`daemon.resume_agents = "ask"`). That is
`spyc -r` plus scrollback. §1a's "structural advantage we cannot claim parity
on" stands for herdr's live handoff; against tuios, the daemon's lead is detach
and SSH drops, not upgrades.

### Strategic read

**What tuios changes in this document:**

- **Reliable status is no longer spyc's alone.** Need 2 in §3 framed the
  differentiator as "spyc does it reliably"; tuios converged on the same
  self-report-first ranking. spyc's edge there is now execution (a held
  `waiting` that outlives a Stop, no polling at idle), not the approach.
- **The review loop is contested.** Need 3 in §3 and the first move in §6 call
  spyc's diff review the only in-process review loop in the TUI lane; tuios ships
  review with line notes sent back to the agent. What stays spyc's is git done
  in-process through gix, and review inside the file manager the user already
  lives in.
- **herdr is no longer small.** It moved to `herdrdev/herdr` and stands at
  **47.8k★** (2026-11-03), up from ~7.4k in June; tuios's own comparison page
  calls it "more widely used". §1a's numbers are from June and owe a refresh.

**Where tuios beats spyc (be honest):** one Inbox that answers approvals across
sessions; review notes that go back to the agent; detach, reattach and remote
sessions; scrollback that survives a restart; and breadth: a browser client,
phones, push notifications, plugins, and a tutor (`tuios tutor`).

**Where spyc wins:** the file manager (tuios's rail lists files; it is not a file
commander); git in-process; MCP that carries the user's working set (cursor,
picks, inventory, worktrees) rather than panes and keystrokes; nothing awake at
idle; and discipline: file- and function-size ratchets against tuios's 86
non-test files over 1,000 lines, and guards that keep the docs true.

**Take, don't chase.** The ideas worth taking are small and agent-pane-shaped:
the libghostty status callbacks spyc doesn't read yet, naming what a blocked
agent asks, a failed turn's state, resuming agents from shell tabs, shell-tab
history across `-r`, and review notes delivered through the user. Not worth
chasing: the two-mode window manager (tuios needed four more modes to patch it),
answering prompts by pressing keys into another program's interface, agents
typing to each other, project files that run on `cd`, and a browser client with
no login.

**Watch conditions.** tuios growing a working-set surface (a real file view, or
MCP tools for what the user has selected) would move it onto spyc's ground.
herdr's tenfold growth since June deserves a fresh pass of §1a.

---

## 1h. Orca — the agent IDE, at a scale nothing else here has (2026-11-23)

[Orca](https://github.com/stablyai/orca) — *"Ship 100x with the agent IDE"*
([orca.dev](https://orca.dev)). Stably AI, "Backed by Y Combinator." Electron,
TypeScript and React, **MIT**. It began as an internal tool, open-sourced on
2026-03-17 and posted as "Show HN: Open Source 'Conductor + Ghostty'" (21
points, [47549197](https://news.ycombinator.com/item?id=47549197)). On 2026-11-23 it stands at **134,334★ and 8,586
forks**, 781 contributors, v1.4.272, with a stable release most days and
Android builds alongside. About 6,100 commits landed in October and 5,900 in the
first 23 days of November. Its README badge counts 205m downloads across
releases; GitHub's language API counts 138 MB of TypeScript in a tree of 34,028
files. The tracker holds 5,352 open issues against 7,375 closed and 903 open pull
requests, and 3,747 issues carry the `bug` label. CodeRabbit named it the
open-source repository it reviewed most in September 2026 (5.6k review runs;
smb06, [50007033](https://news.ycombinator.com/item?id=50007033)).

It is the largest tool in this document by a wide margin: 2.8 times herdr's
47.8k (§1a, 2026-11-03), and in eight months.

> **Provenance.** Counts from the GitHub API on 2026-11-23 (`repos/stablyai/orca`,
> the contributors `Link: rel="last"` page count, `search/issues` and
> `search/commits` totals, `/releases`). The README read whole; the docs read
> at HEAD as `.mdx` (terminal, session restore, notifications, telemetry, the CLI
> reference); `package.json` for the stack. The orca.dev lines quoted below were
> checked against the page's HTML. Issue text from `gh issue view`, HN items from
> the Firebase item API for author and timestamp, and the three blog posts
> fetched whole.

### What it is

A desktop app for macOS, Windows and Linux, with iOS and Android companions. A
repository holds worktrees; each worktree is a workspace whose tabs and splits
hold agents, terminals, a browser, diffs and a Monaco editor.

- **Agents, as a CLI or a chat.** The home page counts "27 supported agents",
  plus any CLI agent. Each runs as its own CLI in an xterm.js terminal ("the same
  xterm.js-based terminal VS Code uses", its docs say), or in a chat view, and a
  conversation moves between the two. The repo's `ghostty` topic refers to a
  Ghostty config and theme import, not the terminal engine.
- **Attention.** Agent tabs show working, waiting for input, completed, and
  completed-but-unread; a bell holds unread notifications across worktrees, with
  a Dock badge, sounds and mobile push. Its Show HN led with a manual "mark as
  unread" for worktrees.
- **Review that goes back to the agent.** Notes on changed lines are sent to the
  agent; commit messages and pull requests are drafted from the diff; failing
  checks and PR review comments go back to an agent to fix. GitHub and Linear
  issues start workspaces.
- **Orchestration.** A coordinator agent splits a task and starts workers in
  their own worktrees. The `orca` CLI lets agents create worktrees, list, read
  and type into terminals (`orca terminal send`), wait for `tui-idle`, drive the
  built-in browser, run computer use, and schedule automations.
- **Persistence.** "A background daemon owns the PTYs": agents survive quitting
  the app, an app crash and the auto-updater. A reboot ends them; the layout and
  the last scrollback come back. That is the shape of spyc's jar (§1a's update of
  2026-11-12).
- **Run anywhere.** An SSH host runs the agents and worktrees while "the editor,
  diff, and UI stay on your laptop"; a paired Remote Orca Server (`orca serve`,
  over Tailscale) owns projects for several clients; per-workspace cloud VMs run
  on the user's own provider account. The phone app pairs with any of them.
- **Bots**, the newest headline: ask a bot in Slack, Linear or GitHub and "come
  back to a tested pull request". A bot runs on the user's own Claude Code or
  Codex subscription on one of their machines. Requests pass through Orca Cloud,
  which keeps recent thread text, undelivered requests and webhook bodies for up
  to seven days; "Orca's default chat permission is Full access."
- **Also:** a browser whose design mode copies an element to the agent, mobile
  emulators, dictation, usage tracking across subscriptions, a plugin catalogue,
  and PostHog telemetry on by default (no content, its docs say; off with
  `DO_NOT_TRACK=1` or `ORCA_TELEMETRY_DISABLED=1`).

No pricing page exists; the site says "Free and open source." Bots need an Orca
account, through Orca Cloud.

### What users actually say (verified)

Unlike herdr in June or tuios, Orca has a real voice outside its tracker, and
most of it is praise from people who came from Conductor or tmux:

> "I went down this path over 6 months ago and had a variety of custom setups
> using tmux, cmux, and more. But since using Orca IDE it feels like a leap in
> usability and robustness." — Reebz, [50150507](https://news.ycombinator.com/item?id=50150507)

> "I switched from conductor to orca because conductor didn’t support mobile app
> working with local instances and didn’t have a good cli/mcp at the time. Very
> happy I switched. I’m extremely productive on mobile." — mchusma,
> [50372452](https://news.ycombinator.com/item?id=50372452)

> "I'm liking Orca largely because of the built in browser with ability to
> select an object(s), write a comment and send it back to the agent." —
> vulture916, [49235682](https://news.ycombinator.com/item?id=49235682)

> "The Orca feature I love most is relay, which lets me run sessions from my
> phone." — James Carr,
> [blog](https://james-carr.org/posts/2026-09-30-current-agentic-development-setup-orca-oh-my-pi/),
> 2026-09-30

Its maintainer's own framing is the one spyc answers from the other side:

> "we beleive in the TUI world but just want a GUI wrapper to help bridge the
> chaos" — nwparker (Stably's CTO), [47771238](https://news.ycombinator.com/item?id=47771238)

The criticism sorts four ways:

- **Breadth over finish.** "I’ve been using Orca as my agent orchestrator du
  jour - but its editor experience is just pathetic. … Orca is a total slopshow
  with way too many features" — bikelang, [50236557](https://news.ycombinator.com/item?id=50236557). "In Orca, it took me
  about half an hour to even find the diff view (hidden behind a panel,
  activated on the top right)" — epistasis, [49234708](https://news.ycombinator.com/item?id=49234708). Because the editor is
  Monaco, the most-wanted requests are an editor's: language servers
  ([#961](https://github.com/stablyai/orca/issues/961), [#3035](https://github.com/stablyai/orca/issues/3035), [#14872](https://github.com/stablyai/orca/issues/14872)), an embedded VS Code ([#7754](https://github.com/stablyai/orca/issues/7754)) and a vim
  mode: "Since the editor isn't modal (no Vim mode), it breaks muscle memory"
  ([#9699](https://github.com/stablyai/orca/issues/9699), open).
- **Weight.** "type 4 letters and wait 2-5 seconds for them to even start
  appearing" ([#6795](https://github.com/stablyai/orca/issues/6795)); freezes with "as much as 13 or 14GB in Orca"
  ([#16038](https://github.com/stablyai/orca/issues/16038)); "Completely unusable" on 1.4.204 ([#21041](https://github.com/stablyai/orca/issues/21041)); 4.33 GB of
  leftover staging folders on Windows ([#7725](https://github.com/stablyai/orca/issues/7725), open). Updates left old
  daemons running: "The UI showed only 8 open sessions, but `ps` showed ~46 live
  Claude Code processes" ([#9138](https://github.com/stablyai/orca/issues/9138), open). On 2026-11-16 the CTO opened
  "Performance 100x'd 🚀" ([#43246](https://github.com/stablyai/orca/issues/43246)), "especially as users scale out with
  thousands of worktrees".
- **An agent can drive the whole app.** The `orca` CLI, run from inside an
  agent's terminal, lists, reads and types into every terminal Orca has open,
  local or on other hosts. A user who ran agents in sandboxed SSH hosts reported
  it as a bug ([#23835](https://github.com/stablyai/orca/issues/23835)); the CTO replied: "It's a valid concern. I think it's
  a give and take as always." The same user wrote it up: "So I uninstalled Orca"
  ([Martin Tapia](https://martintapia.com/blog/2026/i-tried-orca-and-vscode-agents-window-i-went-back-to-tmux-shortly-after),
  2026-09-30, who went back to tmux and neovim over SSH).
- **Sameness.** "T3 Code, Paseo, Conductor, Orca, Jetbrains Air, Jetbrains
  Thinkrail, etc. There's 30 million of these and they all look basically
  identical." — madeofpalk, [50303067](https://news.ycombinator.com/item?id=50303067). A Conductor user who moved to Orca
  for remote control: "these tools are a dime-a-dozen now. I'm not sure that if
  I was hunting for a new tool today that I'd pick up Orca. Maybe Herdr?" —
  phildenhoff, [50369888](https://news.ycombinator.com/item?id=50369888)

### Feature standing (where they differ)

| Area | Orca | spyc |
|---|---|---|
| Host | Electron desktop app, plus phone apps | a terminal program; runs inside an SSH session as it is |
| Files | an explorer tree that drags into a prompt, and a Monaco editor | a vi file commander (marks, harpoon, picks, inventory, git gutter, archives); files open in `$EDITOR` |
| Terminal engine | xterm.js with WebGL | libghostty-vt |
| Agents | 27 named, any CLI; a chat view or the CLI | claude, codex, agy and zot by profile; any program in a tab |
| Attention | per-tab state, unread, bell, Dock badge, phone push | per-tab dots from hooks and MCP self-report, a held `waiting`, `Space !` |
| Review | line notes sent to the agent, drafted commits and PRs, CI failures sent to an agent | in-process gix diff, show and blame in the pager; nothing sent back to the agent |
| Agent control surface | the `orca` CLI: any terminal (read and type), browser, computer use | MCP: the user's working set (cursor, picks, inventory), worktrees, scopes; no tool types into a pane |
| Persistence | a daemon owns the PTYs; survives quit, crash and update, not a reboot | a jar per pane survives spyc quitting; `spyc -r` restores after a reboot |
| Remote | SSH hosts with a local UI, a paired server, cloud VMs, the phone | spyc on the host over SSH; `spyc attach` |
| Accounts, telemetry | an account for bots; PostHog on by default | "No telemetry. No accounts." |

### Strategic read

**What Orca changes in this document:**

- **It names the category.** "Agent IDE" and "ADE" are Orca's words (its repo
  topic `agent-ide`; its home page: "IDEs were built for you. An ADE is built
  for you and your agents: worktrees, terminals, browser, and CLI in one app").
  Warp, JetBrains Air, Spotify's Xirp, Emdash, OpenChamber and a dozen Show HNs
  use the same words. §4 takes up what that means for spyc's label.
- **The GUI lane is no longer macOS-only.** §1 calls the GUI lane "structurally
  locked to one OS", and §4's first structural advantage is the cross-platform
  moat against it. Orca ships on macOS, Windows and Linux, and on phones. What
  remains spyc's is running in the terminal itself: inside the SSH session a user
  already has, on a server with no display, with nothing to install on the
  machine in front of them.
- **Persistence is level.** Orca's daemon and spyc's jar both keep agents
  through a quit and lose them to a reboot.
- **Conductor's users have somewhere to go.** Conductor announced on 2026-11-04
  that it is joining Meta ([50369503](https://news.ycombinator.com/item?id=50369503); its announcement now adds "Plans have
  changed! We'll still be developing Conductor."). Orca imports Conductor
  workspaces, and the users quoted above made that move.

**Where Orca beats spyc (be honest):** the phone app and push; remote hosts and
cloud VMs behind a local UI; bots asked from Slack, Linear and GitHub; review
notes and CI failures sent back to the agent; coordinator and worker
orchestration; a browser that hands elements to the agent; issue trackers;
Windows; and momentum: 781 contributors, a release most days, 134k stars.

**Where spyc wins:** the file manager; keyboard-first and modal throughout,
where Orca has no vim mode even in its editor; any terminal, including over SSH;
weight: one native binary with nothing awake at idle, against an Electron app
whose tracker reports multi-gigabyte memory, freezes and leaked daemons; git
in-process; an agent surface that carries the user's working set and cannot type
into another pane; no account, cloud relay or telemetry; and the guards and
size ratchets, set against 3,747 bug-labelled issues in eight months.

**Take, don't chase.** Worth taking, and small: review notes sent back to the
agent (already on §1g's list), a failing check or PR comment handed to an agent,
and a completed-but-unread state on a tab. Not worth chasing: the phone app, the
chat view, bots, a browser, an editor, cloud VMs and computer use. Each is a
product of its own, and Orca's tracker shows what carrying all of them costs.
Orca's SSH model (agents and worktrees on the host, the interface local) is the
remote shape its users praise; spyc's stated direction, remote that rides SSH
(ROADMAP), gets there by running spyc on the host.

**Watch conditions.** Orca's performance work ([#43246](https://github.com/stablyai/orca/issues/43246)) landing would weaken
the weight argument; a keyboard-modal mode or a terminal client would move it
onto spyc's ground; a fix for [#23835](https://github.com/stablyai/orca/issues/23835) would close the security gap above.

### Update (2026-12-21): whose login runs the agent

An r/Jetbrains thread, "How is Orca doing it but JetBrains can't?" (2026-12-21,
36 points), asked how Orca lets users run Claude Code on their own subscription
when JetBrains says Anthropic's policies don't allow it in its IDEs. The answer
turns on which of Orca's two views a user means.

- **Orca's terminal view** runs the `claude` CLI as published, in a terminal.
  Anthropic's Claude Code legal page allows that when the user signs in: its
  credential rules do not "prevent an end user from signing in to the unmodified
  Claude Code binary with their own Claude subscription"
  ([legal and compliance](https://code.claude.com/docs/en/legal-and-compliance)).
- **Orca's chat view** is built on the Claude Agent SDK
  (`@anthropic-ai/claude-agent-sdk` in its `package.json`). The SDK's page
  says: "Unless previously approved, Anthropic does not allow third party
  developers to offer claude.ai login or rate limits for their products,
  including agents built on the Claude Agent SDK"
  ([overview](https://code.claude.com/docs/en/agent-sdk/overview)). Orca's code
  shows the chat view runs the user's own installed `claude` under the SDK, on
  the same login as the terminal (`src/main/claude/`). Whether Anthropic
  approved that is not public.
- **Orca also manages Claude accounts itself**, in either view: it relays the
  sign-in link and pasted code between a remote user and the local `claude`,
  and keeps a Claude Code home per account, pointing each launch at the one
  selected and writing its credentials when that account signs in again
  (`src/main/claude-accounts/`). The legal page says developers "may not
  collect, store, or intermediate Claude.ai credentials or session tokens —
  sign-in to a Claude account must complete through Anthropic's own flow". That
  code was read only in outline, so this marks a question, not a finding.

Users are split, and worried about their accounts:

> "all it does is attaching some hooks into official claude code. Claude
> subscription does not leave official claude code to orca or any other
> harness." — santhastyle

> "They start Claude in SDK mode for the Chat part, which would mandate API key
> use." — lppedd

> "And people are getting suspended left and right for using such tools." —
> cocotheape (a claim, not checked)

> "One way to do it without breaking Anthrophic ToS is to let users run their
> own Claude Code TUI normally inside that app, but expose app's tools to it." —
> pietrzm

**What it means for spyc.** pietrzm's "one way" is spyc's design: the
unmodified `claude` in a pty, signed in through Anthropic's own flow, with
spyc's tools reached over MCP and its status over hooks (set in Claude Code's
own settings) and OSC 7501. Outside its tabs, the only `claude` spyc runs is
`claude mcp add-json` and `claude mcp remove`, to register that server; it
never starts `claude -p` or the Agent SDK, and never stores or relays a Claude
login or session token. From Claude Code's config it keeps only the
organization name, and its status hook, which runs in Claude Code's
environment, works out which kind of credential a session uses, comparing an
approved key's last 20 characters inside the hook, which reports only the kind.
That is now an answer to give users (§4, objections), and a line to hold: a
chat view, a headless run on the user's login, or a usage gauge that runs
`claude` for the user would each move spyc into the grey area Orca's chat view
raises.

---

## 1i. cmux — the Mac terminal that set the attention bar (2026-12-12)

[cmux](https://github.com/manaflow-ai/cmux) ([cmux.com](https://cmux.com)) is a
native macOS terminal for running many coding agents at once, written in Swift
and AppKit on libghostty, from the same Ghostty project whose VT library spyc
binds (`spyc-vt-sys`). Manaflow, Inc.; its YC profile lists the company as
Summer 2024, three people in San Francisco, founded by Austin Wang and Lawrence
Chen. The app is **GPL-3.0-or-later**; its server parts (the web app, relay and
cloud services) are **BUSL-1.1**, so GitHub shows the licence as "Other".
Created 2026-01-28, on 2026-12-12 it stands at **29,163★ and 2,742 forks**, 260
contributors and about 22,500 commits on main.

It is a fifth of Orca's size (§1h) and smaller than herdr (§1a). The classic app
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

### What it is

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
  `waiting` dot reads (§3, need 2).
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

### What users actually say (verified)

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
> Reebz's Orca comment in §1h

> "really just having workspaces with colors and todos that survive a refresh
> makes it worth it if you run a bunch of agents at one time" — pwillia7,
> [50151619](https://news.ycombinator.com/item?id=50151619)

The maintainers' favourite-feature poll
([#469](https://github.com/manaflow-ai/cmux/issues/469), closed 2026-09-30) put
vertical tabs first with 55 thumbs-up; the socket API took 22, the browser and
splits 20 each, and notification rings 19.

The criticism sorts five ways:

- **Memory.** The "80 GB" in §1's old row was one release: 0.64.8 leaked on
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

### Feature standing (where they differ)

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

### Strategic read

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
  reconnect. The May quote in §1a came after it shipped, from a user it didn't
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

---

## 1j. iTerm2 — the incumbent Mac terminal, now with agent status (2026-12-20)

[iTerm2](https://iterm2.com) is the long-standing macOS terminal, and one of the
three that §1d names as where spyc's Mac users run spyc. Its 3.7 series turned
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

### What it is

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
  status through the Program Status Protocol (OSC 7501, §1f), which Claude Code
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

### What users actually say (verified)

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

The status has the same troubles as everyone's (§3, need 2):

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

### Feature standing (where they differ)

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

### Strategic read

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

---

## 1k. novadeck — the inbox that answers for you (2026-12-21)

[novadeck](https://github.com/novadeck-org/novadeck) ([novadeck.dev](https://novadeck.dev))
is "Run a bunch of coding agents at once, and actually keep up with them": an
Electron app for macOS, Windows and Linux, plus a headless Linux server. It is
**GPL-3.0-or-later**, with a CLA for contributions, and one person's work: on
2026-12-21 it has **104★**, 6 forks, and 1,486 of its 1,520 commits from its
author (the rest from Dependabot and one contributor), in three months
(created 2026-09-19). It ships several releases a day (v1.27.16 on
2026-12-21). It came up in the r/Jetbrains thread of §1h's update, as an example
of a tool an agent reaches over a CLI or MCP.

> **Provenance.** Counts from the GitHub API on 2026-12-21
> (`repos/novadeck-org/novadeck`, contributors, releases, languages). The README
> and `dev-docs/agent-messaging.md`, `agent-workspace.md`,
> `harness-coverage.md` and `server.md` read, and the Claude Code adapter's
> `harnesses/claude/src/dialogs.ts` and `startup.ts` read for how it answers
> and signs in. **GPL: ideas only, no code reused.** It is too new for user
> voices: none were looked for, and the section rests on the project's own text
> and code.

### What it is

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

### Strategic read

**What it shows.** novadeck is the attention board (§3, need 2) taken one step
further: it doesn't only say who needs you, it answers for you from one place,
as tuios's Inbox does in a terminal (§1g). Its terminals stay within
Anthropic's rules as §1h's update reads them: the unmodified CLI, signed in by
the user, with hooks and MCP. Its usage display does not: a headless
`claude -p` on the user's login is the kind of run §1h says spyc should not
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
> [#1027](https://github.com/manaflow-ai/cmux/issues/1027) are still open (§1i).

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
rules near last (§1g). "Reliably" is no longer a differentiator by itself; what
remains is execution, such as a held `waiting` that outlives a Stop and nothing
polled at idle (tuios polls each pane's foreground process every two seconds).

**Boards update (2026-12-21):** a board of every agent is the shape the category
has settled on. A herdr user says herdr has one (§1f), iTerm2's Cockpit and
Session Status tool are one (§1j), Orca has a bell that holds unread
notifications across worktrees (§1h), tuios (§1g) and novadeck (§1k) have
inboxes that answer, and Rex users build their own (§1f). spyc already orders
agents for `Space !` and rolls them up per project; what it lacks is the board.
Filed for 3.1:
- a board of every agent in every project, grouped by what it needs (#2424);
- why an agent needs you: a permission, a question, an error or a finished turn
  (#2425);
- seen and later keys, so a turn can be dismissed or put off without visiting
  it (#2426);
- an agent's background work while it waits, from `background_tasks` (#2427);
- a timeline of agent turns from the events log (#2428);
- the progress of a run of worktrees, such as 2 of 3 merged, which needs a
  design first (#2429).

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
message (§1g). herdr's desktop app has a changes view, and its herdr-reviewr
plugin sends review comments back to the agent (§1a). spyc's is no longer the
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
faithfully. **It is now a jar per pane in 3.0** (§1a's update of that date): a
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
> and tuios ships review (§1a, §1g). Still spyc's alone: a file manager and
> review *in the terminal*, and the MCP bridge.
>
> **2026-11-23:** Orca (§1h) is a cross-platform GUI with review that talks back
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
  with the agent IDE" and tags its repository `agent-ide` (§1h). "Agentic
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
  editor ("just pathetic", §1h). spyc hands files to `$EDITOR` by design, and the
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
  > cocotheape, r/Jetbrains, 2026-12-21 (§1h's update)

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

Reordered after the herdr deep dive (§1a): the **review loop is now the single
uncontested wedge**, and **agent-status is competitively urgent but must be done
the reliable (MCP/hook) way**, not herdr's fragile scrape.

> **2026-11-03:** tuios (§1g) now ships both a review loop and self-report-first
> status, and herdr (§1a) has review in its desktop app and an API for agents to
> report themselves, so moves 1 and 2 are no longer uncontested. They still lead, on
> execution (in-process git, the file manager, nothing awake at idle) rather than
> on being the only ones.
>
> **2026-11-23:** Orca (§1h) sends review notes and failing checks back to the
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
   (§1a's update of 2026-11-12).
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
- **herdr (§1a):** [repo](https://github.com/ogulcancelik/herdr) + issues (open +
  closed, surveyed via `gh` 2026-06-26: detection cluster #671/#634/#673/#803/#773/#656/#655,
  terminal-emulation #816/#696/#722/#283, daemon/macOS #808/#774, features
  #222/#261/#303) · source deep-dive of v0.7.1 (detection manifests, the
  line-delimited-JSON socket API with `events.subscribe`/`pane.wait_for_output`,
  the two-tier hook integration, SCM_RIGHTS live handoff) — **AGPL-3.0; ideas
  only, no code reused.** Verified user voices: [coles.codes](https://coles.codes/posts/herding-agents-with-herdr/) ·
  [maxtokens.ai](https://maxtokens.ai/posts/herdr-agent-multiplexer/) · HN
  [48220211](https://news.ycombinator.com/item?id=48220211),
  [48424303](https://news.ycombinator.com/item?id=48424303),
  [48247248](https://news.ycombinator.com/item?id=48247248) (its flat Show HN).
  **Refreshed 2026-11-03** at [herdrdev/herdr](https://github.com/herdrdev/herdr):
  `gh api repos/herdrdev/herdr` (stars, forks, licence, releases, contributors and
  commits by author), the CHANGELOG and docs at v0.9.5, the blog posts on
  [Y Combinator](https://herdr.dev/blog/herdr-is-joining-y-combinator/) and the
  [seed](https://herdr.dev/blog/herdr-raised-a-seed/),
  [herdr-app](https://github.com/herdrdev/herdr-app), and `agent-detection`
  label counts via `gh api search/issues`. HN via the Firebase item API:
  [48835770](https://news.ycombinator.com/item?id=48835770) (ramnique),
  [50301474](https://news.ycombinator.com/item?id=50301474) (tjansen),
  [49201599](https://news.ycombinator.com/item?id=49201599) (nlh),
  [50298436](https://news.ycombinator.com/item?id=50298436) (the desktop app).
- **The session layer (§1f update, 2026-11-03):**
  [public testing](https://www.superlogical.com/updates/public-testing-beginning)
  and the Rex docs ([installation](https://www.superlogical.com/rex/docs/installation.md),
  [agent skill](https://www.superlogical.com/rex/docs/automate/agent-skill.md),
  [program status](https://www.superlogical.com/rex/docs/build/program-status)) ·
  `gh api orgs/superlogical` (no public repositories) · OSC 7501 adoption in
  [ghostty#14560](https://github.com/ghostty-org/ghostty/pull/14560),
  [ghostty#14630](https://github.com/ghostty-org/ghostty/pull/14630),
  [openai/codex#52725](https://github.com/openai/codex/pull/52725) and Claude
  Code's CHANGELOG (2.1.295) · zmx via `gh repo view neurosnap/zmx` and its
  commits · HN via the Firebase item API:
  [50270714](https://news.ycombinator.com/item?id=50270714) (benjuntilla),
  [50310453](https://news.ycombinator.com/item?id=50310453) (threecheese).
- **tuios (§1g, added 2026-11-03):** [repo](https://github.com/Gaurav-Gosain/tuios) +
  [docs](https://tuios.dev/docs) (every page fetched as Markdown and read whole) ·
  source read at `b06b404` (`docs/AGENT_STATE.md`, `internal/session/agent_source.go`,
  `internal/session/daemon.go`, `internal/lint/git_test.go`) · counts via the GitHub
  API (`/contributors?anon=true`, `/commits` page counts, `/releases`) · issues
  [#1078](https://github.com/Gaurav-Gosain/tuios/issues/1078),
  [#1140](https://github.com/Gaurav-Gosain/tuios/issues/1140),
  [#1272](https://github.com/Gaurav-Gosain/tuios/issues/1272),
  [#1361](https://github.com/Gaurav-Gosain/tuios/issues/1361),
  [#1384](https://github.com/Gaurav-Gosain/tuios/issues/1384) and advisory
  GHSA-78rj-pghh-vh42 via `gh` — **MIT; ideas only, no code reused.** HN via the
  Firebase item API: [45641331](https://news.ycombinator.com/item?id=45641331)
  (its Show HN), [49972214](https://news.ycombinator.com/item?id=49972214)
  (the_gipsy, 2026-10-05). herdr's 2026-11-03 star count from `repos/herdrdev/herdr`.
- **GTM:** [lazygit "5 Years On"](https://jesseduffield.com/Lazygit-5-Years-On/) ·
  [Atuin / Changelog #579](https://changelog.com/podcast/579) ·
  [Why Zellij?](https://poor.dev/blog/why-zellij/) ·
  [HN Launch guidelines](https://news.ycombinator.com/yli.html) ·
  This Week in Rust + Terminal Trove + awesome-ratatui/awesome-tuis submission
  docs.
- **Review:** [rywalker.com/research/supacode](https://rywalker.com/research/supacode).
- **lf (§1e, added 2026-08-12):** [repo](https://github.com/gokcehan/lf) · README
  *Features* / *Non-Features*, `doc.md` (2,309 lines) and `CHANGELOG.md` read at
  master · counts, releases, contributors and per-author history via the GitHub API
  (`repos/gokcehan/lf`, `/releases`, `/contributors`, `/commits?author=gokcehan`;
  commit total from the `Link: rel="last"` page count) · issues
  [#170](https://github.com/gokcehan/lf/issues/170) (archive browsing, open since
  2019-05-22), #1903, #2076, #2563, #2581, #1620, #777 · sixel-on-by-default via
  CHANGELOG #2109 — **MIT; ideas only, no code reused.** Verified user voices, each
  re-fetched from HN's Firebase item API for author + timestamp rather than a
  search snippet: [49268693](https://news.ycombinator.com/item?id=49268693) (RMPR,
  2026-08-12 — the lead for this section, via the "shell exclamation mark" thread),
  [40298792](https://news.ycombinator.com/item?id=40298792) (thworp),
  [25127212](https://news.ycombinator.com/item?id=25127212) (29athrowaway),
  [41797442](https://news.ycombinator.com/item?id=41797442) (nvllsvm),
  [40323990](https://news.ycombinator.com/item?id=40323990) (monopoliessuck),
  [43419584](https://news.ycombinator.com/item?id=43419584) (ac29),
  [45272749](https://news.ycombinator.com/item?id=45272749) (yuvadam),
  [32436331](https://news.ycombinator.com/item?id=32436331) (rahen). Wider-lane
  star counts (superfile / nnn / ranger / broot / joshuto / walk) from the same API
  pass.
- **Yazi (§1d):** [repo](https://github.com/sxyazi/yazi) + [docs site](https://yazi-rs.github.io)
  (the canonical feature list; the README bullets are a subset) · PR #4005
  (OSC 72 drag-and-drop, merged 2026-05-28). Snapshot last refreshed 2026-07-01,
  spyc-side; Yazi still v26.5.6. Full standalone history archived at
  `docs/archive/YAZI_COMPETITIVE_REVIEW.md`.

- **Orca (§1h, added 2026-11-23):** [repo](https://github.com/stablyai/orca) ·
  [orca.dev](https://orca.dev) home page and the bots, bot security and
  ways-to-run pages · README and the docs at HEAD (`model/session-restore.mdx`,
  `terminal.mdx`, `notifications.mdx`, `telemetry.mdx`, `cli/reference.mdx`)
  and `package.json` · counts via the GitHub API (`repos/stablyai/orca`,
  contributors page count, `search/issues`, `search/commits`, `/releases`,
  `/languages`) · issues [#961](https://github.com/stablyai/orca/issues/961), [#3035](https://github.com/stablyai/orca/issues/3035), [#6795](https://github.com/stablyai/orca/issues/6795), [#7725](https://github.com/stablyai/orca/issues/7725),
  [#7754](https://github.com/stablyai/orca/issues/7754), [#9138](https://github.com/stablyai/orca/issues/9138), [#9699](https://github.com/stablyai/orca/issues/9699), [#14872](https://github.com/stablyai/orca/issues/14872), [#16038](https://github.com/stablyai/orca/issues/16038), [#21041](https://github.com/stablyai/orca/issues/21041),
  [#23835](https://github.com/stablyai/orca/issues/23835) (with the CTO's reply) and [#43246](https://github.com/stablyai/orca/issues/43246) via `gh issue view` — **MIT;
  ideas only, no code reused.** HN via the Firebase item API:
  [47549197](https://news.ycombinator.com/item?id=47549197) (its Show HN), [47771238](https://news.ycombinator.com/item?id=47771238) (nwparker), [50150507](https://news.ycombinator.com/item?id=50150507)
  (Reebz), [50372452](https://news.ycombinator.com/item?id=50372452) (mchusma), [49235682](https://news.ycombinator.com/item?id=49235682) (vulture916),
  [50236557](https://news.ycombinator.com/item?id=50236557) (bikelang), [49234708](https://news.ycombinator.com/item?id=49234708) (epistasis), [50303067](https://news.ycombinator.com/item?id=50303067)
  (madeofpalk), [50369888](https://news.ycombinator.com/item?id=50369888) (phildenhoff), [50007033](https://news.ycombinator.com/item?id=50007033) (smb06), and
  [50369503](https://news.ycombinator.com/item?id=50369503) with [Conductor's announcement](https://www.conductor.build/announcement).
  Blog posts: [Martin Tapia](https://martintapia.com/blog/2026/i-tried-orca-and-vscode-agents-window-i-went-back-to-tmux-shortly-after),
  [James Carr](https://james-carr.org/posts/2026-09-30-current-agentic-development-setup-orca-oh-my-pi/).
  The "agent IDE" / "ADE" label count from HN Algolia story searches for both
  phrases.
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

- **Boards and logins (§1f, §1h, §3 and §4 updates, 2026-12-21):** the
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
- **novadeck (§1k, added 2026-12-21):** [repo](https://github.com/novadeck-org/novadeck)
  · its README, `dev-docs/agent-messaging.md`, `agent-workspace.md`,
  `harness-coverage.md` and `server.md`, and `harnesses/claude/src/dialogs.ts`,
  `startup.ts` and `usage.ts` · counts via the GitHub API
  (`repos/novadeck-org/novadeck`, contributors, releases, languages) —
  **GPL-3.0-or-later; ideas only, no code reused.**

**Verification caveats.** Six mined quotes were discarded because the text was
real but credited to the wrong author (e.g. a comment by the cmux dev attributed
to a different commenter) — they are *not* used here. One cmux issue (#4005, the
argv-denylist breakage) had its body verified but its comments unreachable, so
only the body claim is relied on. X/Twitter quotes were login-gated and verified
via indexed snippets rather than direct fetch. All counts/versions are mid-June
2026 and will drift.
