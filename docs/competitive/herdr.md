# 1a. herdr — the closest twin (deep dive, June 2026)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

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

## What users actually say (verified)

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
  May 2026, two months after `cmux ssh` shipped; see [§1i](cmux.md)):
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

## The decisive signal: its two headline features are its two biggest bug clusters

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

## Strategic read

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

## Update (2026-11-03): herdr became a funded company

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

## Update (2026-11-12): spyc's answer to the daemon changed

"Should not chase" rested on one objection: a daemon owning the PTYs and the
Model fights spyc's single-process MVU core. spyc's 3.0 answer avoids it
rather than paying for it. A `spyc-jar` per pane owns that pane's PTY and
nothing else, outlives spyc, and replaces its own binary in place by passing
its descriptors across an `exec`, herdr's live handoff done per pane. spyc
stays one process holding the Model, in a jar of its own when it has to outlive
its terminal. The protocol froze at version 1 after a staged spike on macOS
and Linux (`docs/architecture/jars/decisions.md`, `docs/archive/PANE_JAR_SPIKE.md`);
it shipped in 3.0.0, so a tab's program outlives spyc there as it does in herdr.
herdr's handoff bug ([#808](https://github.com/ogulcancelik/herdr/issues/808),
macOS responsible-process loss) is one the spike checked: with the terminal
that started a jar killed, its program still read `~/Documents`, the pasteboard
and a Keychain item, and a jar keeps its PID across its own upgrade.

## Sources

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
