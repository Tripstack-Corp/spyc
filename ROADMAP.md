| [`docs/drafts/ENDED_WHILE_AWAY.md`](docs/drafts/ENDED_WHILE_AWAY.md) | Draft: a tab's command that ended with no spyc there isn't run again by `spyc -r` ([#2788](https://github.com/Tripstack-Corp/spyc/issues/2788)). Three questions wait for the owner. |
# spyc roadmap

The strategy layer — thesis, current state, the 2.2, 2.3 and 3.0 arcs,
non-goals, and the decisions log. The per-item **backlog lives in [GitHub Issues](https://github.com/Tripstack-Corp/spyc/issues)**
(organized on the [roadmap board](https://github.com/orgs/Tripstack-Corp/projects/1));
`CHANGELOG.md` is the shipped history. Detailed designs for not-yet-started work
live in `docs/drafts/`; shipped or parked plans are archived in
`docs/archive/`.

## Thesis

spyc is the working set, shared. A vi-keyboard-driven file commander is the
human's view of it; MCP is the agent's. A multiplexer shares a *screen* with an
agent — cells, bytes, scrollback to scrape. spyc shares state that already
means something: cursor, picks, inventory, filter, branch, worktree. The target
user is a developer who thinks in vi motions and wants their agents in the same
session, reading the same context — not one window over, not in a browser tab.

The arc follows from that sentence. 2.2 gives every participant an identity
(pane-identity transport). 2.3 grows the session to everything you're working
on (Projects: one process, many working sets, one attention signal). 3.0 makes
the session outlive the terminal that started it.

The benchmark stays `tmux` + `claude` — better on context today, better on
durability after 3.0, at which point the target user's stack simply no longer
contains tmux. That is the full extent of the tmux claim: we don't replace it
for anyone else; we remove the reason our user runs it.

## Where we are

3.0 is out: agents and other programs outlive spyc, its terminal and a crash
(see "The 3.0 horizon" below). 3.1 is out too: tabs, files and folders on other
machines, and a board that the agents of a project share
([plan](docs/drafts/PLAN_3_1.md)). 3.2 is being built.
[`CHANGELOG.md`](CHANGELOG.md) has what each release brought. The rest of this
section says how spyc got here.

The structural foundation has been **done** for a while: the full MVU/Elm
migration (Model/Runtime/ViewState split, effects-as-data, single message
channel, pure render), the `app/mod.rs` decomposition (from 12.4k lines to under
the 600 a guard allows), the complete git→gix migration
(100% in-process, guard-enforced, with in-house side-by-side diff/show/blame
views), off-thread PagerStream (grep / git-view / agent transcripts on one
seam), and unified input routing (`route_input`/`InputSink`, `Focus` as the
routing authority).

The **file-size rule is a ratchet** in `src/size_guard.rs`: at most 1,000 lines
of non-test code and 3,000 lines in all. Files over a limit when the guard
landed are pinned there and may only shrink, so its pin lists are the
decomposition backlog. Read them rather than a number written down here.

The thesis work shipped over 1.x and 2.0: agent-awareness dots and
notifications, the worktree MCP suite, the merge/scope registry, the in-process
review loop, the vertical split, Lua scripting, and the chord/leader overhaul.
The competitive review
([`docs/COMPETITIVE_REVIEW.md`](docs/COMPETITIVE_REVIEW.md)) named these as
spyc's wedge; the mechanics are documented in
[`docs/AGENT_ORCHESTRATION.md`](docs/AGENT_ORCHESTRATION.md), AGENTS.md and
ARCHITECTURE.md.

2.0 was the distribution pass — public repo, signed binaries, brew / apt /
crates.io, Show HN. Its plan is archived at
[`docs/archive/LAUNCH_PLAN_2_0.md`](docs/archive/LAUNCH_PLAN_2_0.md), with the
done-criteria confirmed and the parts that never shipped named. 2.1 shipped:

- **An installable agent skill** (#187). `spyc --install-skill` writes an
  embedded usage guide into Claude Code's, codex's and agy's personal-skills
  dirs, offers a `[Y/n]` update when spyc's copy moves ahead, and never
  clobbers local edits unprompted. The MCP `initialize` handshake has to stay
  short, so the depth ships here instead.
- **agy support, and gemini removed** (#194), with a scrape fallback for the
  `Blocked` state agy's hooks can't report and session pinning from its hook
  payload rather than spawn proximity (#202, #285, #287).
- **The mouse suite, on by default** (#212–#234, plus follow-ups through #387):
  the wheel scrolls whatever is under the pointer, three button gestures,
  drag-select in four surfaces. The Non-goals entry narrowed to match — mouse
  support is no longer a non-goal; mouse-first design still is.
- **Archive browsing** (#301–#334, closing
  [#149](https://github.com/Tripstack-Corp/spyc/issues/149)). Walk into a zip
  or tarball, change what's inside, `:archive write` repacks and verifies. A
  mount is an index, not a directory, so entering a huge zip extracts nothing.
- **Image capture, preview and the `^a g` gallery** (#300, #302, #304) — what
  the agent received, plus anything pasted and not yet sent.
- **Per-character intraline diff highlight**, on by default (#351, #364).
- **A security and correctness pass.** The MCP `root` override is validated
  rather than documented (F1, #237), persistent writes go through
  `write_atomic` (F3, #238), there is one state-root resolver (F6, #239), and
  the fuzz targets build for a target that can run them and go weekly in CI
  (F5, #242). The pre-2.1 review that followed put six reviewers and a referee
  over `v2.0.0..HEAD` and closed 58 findings across eight passes; the reports
  are archived under
  [`docs/archive/review-2.1/`](docs/archive/review-2.1/).

v2.1.1 adds one packaging fix: `docs/ABOUT.md` is compiled into the binary via
`include_str!` and was missing from the published crate (#426).

2.2 brought what is listed under "Road to 2.2" below, and work its plan never
scoped: the pager's markdown outline folding and heading motions (#439) and the
renderer fixes that came before it (#436), the apt repo deployed as a Pages
artifact instead of a `gh-pages` branch (#441, #443) and the Canadian-English
prose guard (#449). 2.3 was Projects, and 2.4 the menus (both below).

## Working tracks

Work proceeds along three parallel tracks. They're not strictly sequential;
distribution work can land while thesis work is still in flight, and
foundations work continues throughout.

- **Foundations** -- testing, hardening, build hygiene. The minimum to not
  embarrass ourselves and to make every other change safer.
- **Thesis** -- deepening the agent integration until the split-pane workflow
  is measurably better than `tmux` + `claude` for the target
  audience. This is where the tool earns its reason for being.
- **Distribution** -- release automation, signing, packaging, docs.  Turns a
  repo into a tool people can install, trust, and find.

## Road to 2.2

2.2 landed the prerequisites Projects needed and closed the bugs a daily driver
hit weekly. Every item was one or the other. Scope and sequencing:
[`docs/archive/V2_2_PLAN.md`](docs/archive/V2_2_PLAN.md). It was tagged on
2026-10-15.

- **The VT engine: libghostty-vt replaces vt100** (#459, #461, #462, #465,
  #466). This item joined the scope after the spike reported. The soak has
  produced two fixes so far: an erased cell keeps its background under SGR
  (#470), and DEC mode 2027 is enabled, so an emoji cluster takes the width
  `ui::display_width` budgets for it (#485). Evidence and the gate addendum are
  in [`docs/archive/VT_ENGINE_SPIKE.md`](docs/archive/VT_ENGINE_SPIKE.md).
- **[#58](https://github.com/Tripstack-Corp/spyc/issues/58): configurable
  startup pane tabs** (#482), per the now-archived
  [`docs/archive/PANE_STARTUP_TABS_PLAN.md`](docs/archive/PANE_STARTUP_TABS_PLAN.md).
  The same PR fits every tab into the bar. Keeping shared-prefix labels
  distinct when they crop is
  [#483](https://github.com/Tripstack-Corp/spyc/issues/483).
- **The daily-driver bug set.** The first keystrokes into a fresh pane
  now reach the child (#464, closing
  [#326](https://github.com/Tripstack-Corp/spyc/issues/326)).
  [#34](https://github.com/Tripstack-Corp/spyc/issues/34) closed on both
  halves: SGR 2 (#457, closing
  [#452](https://github.com/Tripstack-Corp/spyc/issues/452)) and the four
  engine defects the swap fixes (#465). And a `remove_worktree` that fails
  partway no longer strands the worktree, while one an older spyc left
  half-removed is finished on retry (#500, closing
  [#327](https://github.com/Tripstack-Corp/spyc/issues/327)). `^a s` anchors
  paths on the receiving pane's own cwd, read at delivery, instead of on
  PROJECT_HOME (closing [#9](https://github.com/Tripstack-Corp/spyc/issues/9)),
  so [#71](https://github.com/Tripstack-Corp/spyc/issues/71)'s templates
  inherit a settled anchor. Two spycs in one directory each keep their own
  agents, with nothing to take over (#509, closing
  [#22](https://github.com/Tripstack-Corp/spyc/issues/22) and
  [#11](https://github.com/Tripstack-Corp/spyc/issues/11)). And a `spyc -r`
  that restores a project elsewhere anchors its agents' MCP on that project,
  not the launch directory, with the context file out of the working tree
  (#525, closing [#523](https://github.com/Tripstack-Corp/spyc/issues/523)).
- **[#40](https://github.com/Tripstack-Corp/spyc/issues/40): columns are
  addressed by handle** (#504), the projects prep. Only render and fs-watch
  name `state.left` / `state.right`; everything else goes through `cur()`,
  `col(side)` or `active_sides()`, and a guard holds it there. Widening that
  guard first found nine places that acted on column a from column b, fixed
  in #502: among them, a graveyard purge in b trashed the entry under a's
  cursor.
- **[#491](https://github.com/Tripstack-Corp/spyc/issues/491): pane-identity
  transport** (#507), option B of
  [`docs/archive/pane-identity-transport-proposal.md`](docs/archive/pane-identity-transport-proposal.md).
  The `spyc --mcp` proxy sends its `$SPYC_PANE_ID` in `initialize` and the
  server binds that connection to the tab. `get_spyc_context` adds the caller's
  own tab as `pane`, and `report_status` and the scope tools default to it.
  Narrowing a `root` override to the calling pane is dropped (decisions log,
  2026-09-30). Attribution, not authorization — SECURITY.md says which.
- **[#490](https://github.com/Tripstack-Corp/spyc/issues/490): crates.io
  publishing.** The release job publishes `spyc-vt-sys` before spyc (#499),
  0.1.0 is on crates.io, and CI packages both crates on every PR.
- **[#8](https://github.com/Tripstack-Corp/spyc/issues/8): session forking
  (`^a F`)** (#516). The active tab's conversation carries on in a new tab as a
  branch, and the original stays put: claude via `--resume <id>
  --fork-session`, codex via `codex fork <id>`, and a tab with no conversation
  as a copy of itself. agy and zot can't branch, and `^a F` says so rather
  than opening one conversation twice. It took `F` because `^a f` already
  flips the split's height from the pane.
- **[#71](https://github.com/Tripstack-Corp/spyc/issues/71): prompt
  templates** (#517). `[prompts]` in `~/.spycrc.toml` names the messages you send an
  agent over and over, and `map KEY prompt <name>` or `:prompt <name>` types
  one into the active pane tab with the picks (`%`), the inventory (`%i`) or
  the directory (`%d`) filled in, anchored the way `^a s` anchors paths. It is
  typed, not sent, and a project file can neither bind one nor define one.
- **The status bar shows only what differs from rest** (#521). The suffix
  listed every field on every frame, as wide as a path; now
  `[picks:0 inv:0 m1:on m2:on hidden:1 sort:name]` is `[hidden:1]`, short
  forms (`[h:1]`) take over when the words would cut the path, and
  `[layout] status_flags = "full"` keeps the old bar.

- **[#492](https://github.com/Tripstack-Corp/spyc/issues/492): the Projects
  design, [`docs/archive/PROJECTS_PLAN.md`](docs/archive/PROJECTS_PLAN.md)**
  (#520, #535), approved on 2026-10-12 (decisions log). It answers the 2.2
  plan's seven questions, so 2.3's code can start.

- **[#619](https://github.com/Tripstack-Corp/spyc/issues/619): agent wiring
  in user scope** (#621, #622, #625, #626, #627, #632). An agent's MCP entry
  and status hooks go into its own configuration once, after one `[Y/n]` per
  agent; nothing is written into projects, and older versions' project copies
  are taken out. `spyc --mcp` serves only the agents spyc launched (decisions
  log, 2026-10-12).

## The 2.3 horizon: Projects

The goal is to stop managing multiple terminal windows. A project wraps spyc
sessions: a project switcher, a `projects` status-bar segment, several agents
per project, one attention signal across all of them, and recovery that
restores every project rather than one. All in one process.

CounterTop rejected that route. `docs/archive/V1_60_PLAN.md` lists "lift App
state into `Vec<Workspace>` with an active index" as one of three candidates
and rules it out — too much state to lift, complicates persistence and the
process model — choosing siblings + mirror instead: independent peer spycs,
frame mirroring over the MCP socket, input forwarding, headless `--detached`
instances. That design was parked on 2026-07-02 for fighting spyc's
single-process sync core, and it stays parked. The rationale applied to the
mirror rather than to the goal: with one process there is nothing to mirror,
forward, or run headless.

Four things changed since. MVU is complete and guard-enforced, so lifting App
state is a bounded question about which fields move. Vsplit Stage 2 already
runs a second full `Commander` — own cwd, git, harpoon, worktree-scoped MCP —
in one process. Agent-awareness dots and desktop notifications already run
per-process, so aggregating attention across projects costs little. And the
pane-identity transport (2.2) gives every MCP connection an identity that
extends to project attribution.

Deferred, and not part of Projects v1: frame mirroring, input forwarding,
cross-process discovery, headless *peers* (a second spyc that another spyc
discovers, mirrors or forwards to) and CounterTop. They may be revisited later.
Durable sessions are a different thing: they return in 3.0 as a jar per pane,
and a jar is not a peer. It holds one program's PTY and nothing of the Model,
so nothing is mirrored. See "The 3.0 horizon" below.
[`docs/archive/PROJECTS_PLAN.md`](docs/archive/PROJECTS_PLAN.md), a 2.2
deliverable approved on 2026-10-12, is the design. Tracked as
[#99](https://github.com/Tripstack-Corp/spyc/issues/99), closed on 2026-10-21
with all eight steps landed. 2.3 ships on Projects alone; UX 2.0 is 2.4
(decisions log, 2026-10-21).

## The 2.4 horizon: UX 2.0

The [UX 2.0 plan](docs/archive/UX_2_0_PLAN.md) gave every object spyc draws (a
file row, a pane, a tab, a divider, a status segment, the pager) a menu of the
actions that apply to it, opened with `.` or a right-click, and each entry
shows the key that does the same thing. A Makefile's menu is its targets. Its
slices followed Projects (owner decision, 2026-10-11), and the plan absorbed
`CLICKABLE_MENUS_PLAN.md`. Its slices landed on `main` for 2.4 (#880–#962),
and the plan is archived.

**Candidate addition, not committed to 2.3:** the
[Git review workspace proposal](docs/drafts/GIT_REVIEW_WORKSPACE_PLAN.md)
connects Changes, branch Compare, History, and shared agent review context.
Its scope and sequencing need review; Projects remains the primary objective.
The proposal retains in-process `gix` for review and records a dated backend
assessment; complete Git write workflows and any backend exception are
assessed separately.

## The 3.0 horizon: Slow Cooker (durable sessions)

Shipped as 3.0. The goal was that spyc stops needing tmux underneath it. Detach, close the
laptop, let the agents keep working; `spyc attach` restores the client and
everything is where you left it.

The shape is a jar per pane. Each pane's program runs in its own `spyc-jar`,
a small process that owns the PTY and outlives spyc; spyc owns each jar over a
unix socket, one owner at a time, and read-only readers may watch. spyc itself
runs in a jar of its own, entered lazily, so it outlives its terminal: detach,
and MCP, the hooks and the scope registry stay up while you're away. A jar
replaces its own binary in place, so an upgrade or a crash of spyc no longer
ends an agent's turn, and a project's jars can move to another spyc. spyc
stays one MVU process; the jar holds a PTY, not the Model. Explicitly not a
general-purpose multiplexer, no cross-machine protocols (remote rides SSH),
and no binary state-replication ambitions — that is Superlogical's fight and
zellij's category, and neither is ours. The protocol is private to spyc and
froze at version 1 on 2026-11-24, after reopening on 2026-11-12 and 2026-11-15
([`docs/architecture/jars/decisions.md`](docs/architecture/jars/decisions.md), proved by
[`docs/archive/PANE_JAR_SPIKE.md`](docs/archive/PANE_JAR_SPIKE.md),
[#1099](https://github.com/Tripstack-Corp/spyc/issues/1099)).

The architecture already affords it. MVU's single message channel means every
inter-message tick is a quiescent, mutation-safe snapshot boundary, so state
capture falls out of the pre-2.0 migration rather than needing new machinery.
The 2.3 Projects work supplies the rest: the per-project state inventory and
the recovery manifest are the same inventory an attach snapshot needs, which is
why `PROJECTS_PLAN.md` is asked to answer for each field whether it serializes
or is rebuilt client-side.

The user-facing words are **detach** and **attach**. "Session" stays an
agent-conversation term — session forking, `/resume`, session pinning — and the
durable thing gets no noun of its own: it is just spyc, still running.

The VT-engine spike has reported (`docs/archive/VT_ENGINE_SPIKE.md`), and its
recommendation moved forward rather than back: **the engine landed for 2.2**
(#465), so it gets a full release of daily dogfood soak before a reattach
depends on it.
That closes the engine question this horizon was waiting on — screen
reconstruction fidelity is load-bearing the moment a client reattaches, and the
incumbent reconstructs 0% of scrollback. It did **not** commit 3.0's own scope; the
jar's decisions since have settled detach and attach, the jar's lifecycle and
its protocol (above). The known-hard bug class the spike priced only in part —
reattaching into a *different* terminal emulator, where cell size, kitty/sixel
capability and colour depth all change mid-session — is where that scope has to
start. The spike settled the text half (the engine's emit is parameterized by
target capability, 13 independent toggles) and explicitly left in-pane graphics
reconstruction unpriced, flagging it for `PROJECTS_PLAN.md` to answer as a
"serializes or is rebuilt client-side" question. Tracked in
[#1099](https://github.com/Tripstack-Corp/spyc/issues/1099), on the `3.0`
milestone.


## Backlog & roadmap

The live, actionable work — features, fixes, tooling, and the speculative
icebox — is tracked in **[GitHub Issues](https://github.com/Tripstack-Corp/spyc/issues)**,
labelled by `area:*` / `type:*` and organized on the **[roadmap board](https://github.com/orgs/Tripstack-Corp/projects/1)**. Signposts:

- **`2.2` milestone** — the scoped 2.2 work, complete (see "Road to 2.2" above).
- **`2.3` milestone** — Projects, complete (see "The 2.3 horizon: Projects" above).
- **2.4** — UX 2.0 (see "The 2.4 horizon: UX 2.0" above).
- **3.0** — durable sessions (see "The 3.0 horizon" above).
- **3.1** — other machines and the agents' board ([plan](docs/drafts/PLAN_3_1.md)).
- **`3.2` milestone** — what is being built.
- **`icebox`** — speculative / nice-to-have ideas.
- **`needs-design`** — items with a design doc in `docs/drafts/` or needing a spike.
- **`needs-repro`** — reported, not yet reproducible; evidence wanted before design.
- **`good first issue`** — small, self-contained entry points.

This file is the *strategy* layer — thesis, current state, the 2.2, 2.3, 2.4
and 3.0 arcs, non-goals, and the decisions log. The per-item backlog lives in Issues;
detailed designs for not-yet-started work are in `docs/drafts/`;
shipped or parked designs are archived under `docs/archive/`.

## Non-goals

These are things someone will inevitably ask for. The answer is no,
and the roadmap committing to that saves a lot of drift.

- **Native Windows support.** WSL is the supported story.
  `portable-pty` technically works on Windows but debugging the
  failure modes is a tax we're not paying. (A future crate split — the
  archived Mise en Place design — would isolate platform code so a
  volunteer *could*; that's the extent of the commitment.)
- **Plugin system.** A decade of maintenance debt for a feature 3% of
  users will touch. The `.spycrc` DSL and keymap extensibility are
  the customization surface.
- **Localization.** English only.
- **Telemetry.** Not even anonymized opt-in. The greybeard half of
  the audience will not forgive it and the vibe-coder half won't
  notice it's missing.
- **SLSA L3 / supply-chain theatre.** Minisign + SBOM + a
  reproducible-build job are proportionate. Full SLSA attestation is
  not.
- **A mouse-*first* UI.** Note the narrowing: real mouse reporting
  **shipped and is on by default** (`[mouse] capture` — wheel scrolls
  whatever is under the pointer, left/middle/right buttons, drag-select
  in four surfaces, `:mouse on|off|auto`), so "mouse support" is no
  longer a non-goal. What stays out of scope is mouse-first design —
  every action keeps a keybinding, and no affordance is reachable only
  by pointer. Keys remain the API.
- **A general-purpose multiplexer.** Multi-client attach, cross-machine
  session protocols, multiplayer, production-ops surfaces — the funded
  players can have that category. The durability work in 3.0 is scoped to
  one user and one machine, with one owner per pane and read-only readers,
  and stops there.
- **tmux command compatibility.** We have our own bindings.
- **Persistent search index** (tantivy/ctags). Ripgrep on a 100K-file
  repo is sub-second cold; the maintenance burden isn't worth it.

## Decisions log

Condensed record of the choices that shaped current behaviour — kept
so we don't re-litigate them. Full history in CHANGELOG.md.

- **Sync end-to-end, no tokio.** `std::thread` + one mpsc channel.
  Revisit never; async would be a regression for this workload.
- **MVU landed pre-2.0** (2026-05-30) so the launch ships on the
  clean foundation; strangler-fig, every phase behaviour-equivalent
  behind green CI. Shipped.
- **`^Z` backgrounds tasks** despite overriding terminal-suspend
  muscle memory — consistent with spyc trapping most ctrl-combos.
  Backgrounded tasks don't survive `spyc -r` (children tied to the
  spyc PID; reattach is a rabbit hole; quit-time prompt covers it).
- **Task-viewer shape**: exited tasks auto-promote to buffer history
  on view-close instead of an explicit dismiss step.
- **No persistent search index** — see Non-goals.
- **Pane terminals run DEC mode 2027 (grapheme clustering) enabled**
  (#484). Forced rather than preferred: ratatui is spyc's only
  writer to the host and already measures clusters that way, as does
  `ui::display_width`, so the engine was the sole component modelling
  the mode disabled. See docs/architecture/panes.md → "Grapheme clustering".
- **Claude restore types `/resume <sid>`** into a fresh spawn (the
  `--resume` CLI flag has a mount-crash regression) with
  verify-and-retry on the Enter; codex restores via
  `codex resume <UUID>` directly; agy uses `--conversation <UUID>`;
  zot the session its command names, else it starts fresh.
- **OSC 72 DnD deferred** until a second terminal (beyond kitty)
  implements it.
- **Renovate auto-merges patch bumps** once public (May 2026); minors
  grouped weekly; majors labelled.
- **macOS CI deferred to post-launch**; PR template asks
  cross-platform contributors to run `make check` locally.
- **git is 100% in-process gix** in production, guard-enforced; no
  subprocess git, no gix repo open on the 1 Hz poll.
- **Crate-over-handroll**: prefer a small focused crate (features
  trimmed) over shelling out or reimplementing (libproc over
  ps/lsof). "Lightweight" means small runtime + few transitive deps,
  not "avoid crates."
- **No `unsafe` going forward** — DI / rustix / signal-hook over raw
  libc; unsafe is exceptional and isolated (a future crate split would
  give it a dedicated crate).
- **The MCP `root` override is validated, not merely documented.**
  `get_file_content`'s traversal check anchors on a caller-supplied
  root, so `root: "/"` made it decorative. Enforcement beats a
  SECURITY.md caveat because harnesses auto-approve MCP tool calls
  while gating shell execution behind per-command prompts — there,
  `search_content(root: "/")` bypasses a boundary the *user* believes
  exists. ("The agent has Bash anyway" only holds where it does.)
  Three constraints, in order of how easily they're lost:
  1. The allowed set is **cursor-independent**. Anchoring on
     `search_root`/`project_home` alone rejects the agent's own
     worktree the moment the user browses elsewhere — and a rejected
     call doesn't stop the agent, it sends it to unscoped `Bash rg`.
     Over-tight scoping produces bypass, not safety.
  2. It reuses the **trusted-root sidecar** (`write_root_marker`),
     already spyc's boundary for marker discovery. One root concept,
     not two — and `root_matches` already does the canonical compare
     that keeps symlinked worktrees from false-rejecting.
  3. Per-pane attribution — validating against the *calling* pane's
     cwd — is the target design, blocked on transport: `SPYC_PANE_ID`
     reaches the pane's env, but read-tool dispatch resolves through
     the context file, which carries no pane identity.
- **`^a s` anchors on the pane's live cwd, not on `PROJECT_HOME`**
  (2026-08-19). `PATH_HANDOFF_PLAN`'s Option A: a path under the target
  pane's live cwd goes out relative, everything else absolute, and the
  absolute tier is never `~`-collapsed (claude's `Read` won't reliably
  expand it). The old anchor hands an agent working in a worktree a path
  that resolves against the wrong directory. An unknown `live_cwd` falls
  through to absolute, so the failure mode is verbose rather than wrong.
  Prompt templates ([#71](https://github.com/Tripstack-Corp/spyc/issues/71))
  use the same anchor. The general handoff problem — terse tokens,
  submit hooks, consumer-aware `^a s` — stays exploration under
  [#59](https://github.com/Tripstack-Corp/spyc/issues/59).
- **CounterTop stays parked as an *architecture*; the multi-project
  goal is reopened for 2.3 on the monolith route** (2026-08-19). What
  fought the single-process core was siblings + mirror — peer discovery,
  frame mirroring, input forwarding, headless `--detached` spycs — and
  that stays archived. With one process there is nothing to mirror, so
  2.3 takes the route V1_60 rejected: one process, many projects. Four
  things changed since the 2026-07-02 parking. MVU is complete and
  guard-enforced, so lifting App state is a bounded question. Vsplit
  Stage 2 already runs a second full `Commander` in-process.
  Agent-status dots and notifications are already per-process. And #40
  landed as the prep refactor. Depends on the pane-identity transport
  (2.2) for project attribution; `docs/archive/PROJECTS_PLAN.md`, a 2.2
  deliverable, is where it gets argued.
- **The 3.0 horizon opens on durable sessions, via the daemonized
  monolith** (2026-09-04). A headless spyc owns the PTYs, agent children and
  Model; a thin client attaches over the existing unix socket and renders.
  One user, one machine, one attached client — not a multiplexer. What
  changed is the premise, not the appetite: the `^Z` entry above reasons
  about children tied to a dying spyc PID under a dying TTY, and a daemon's
  children hang off a process that doesn't die. That entry stays as written;
  the log records what was decided when, and doesn't rewrite it. This is the
  CounterTop pattern a second time — the parking rationale named mechanisms
  (mirroring, forwarding, discovery), not the goal, and those mechanisms stay
  archived, while a monolith needs none of them. Positioning never says "tmux
  replacement": the claim is only that our user's stack stops containing
  tmux, and the tmux-command-compatibility non-goal is unchanged. Vocabulary
  is fixed to detach/attach, with "session" reserved for agent
  conversations. Scope does not commit until the VT-engine spike reports —
  reattaching into a different terminal emulator is the bug class to price
  first.
- **The VT engine becomes libghostty-vt, and it lands in 2.2 — not 3.0**
  (2026-09-04). A three-way differential spike
  (`docs/archive/VT_ENGINE_SPIKE.md`, harness `spikes/vt-engine/`) measured
  vt100 0.16.2, wezterm-term and libghostty-vt over a 26-case corpus, 50,000
  fuzz iterations and a rehydration round trip. **wezterm-term is excluded
  structurally:** unpublished on crates.io, so reachable only by a git
  dependency, and `cargo package` refuses one. **vt100 is excluded on
  rehydration:** it reconstructs the visible screen perfectly and **0%** of
  scrollback, and `all_contents_formatted` has been an open upstream PR since
  2021-01-30 on a project with bus factor 1, 14 months silent and 15 open PRs
  (three of them panic fixes). **libghostty-vt is adopted**: 99.5% scrollback
  reconstruction, capability-parameterized emission (13 independent toggles —
  the thing that prices reattaching into a different emulator), 2.0× the
  incumbent's throughput at the shipped build (see the gate entry below —
  the 3.7× first recorded was a `ReleaseFast` archive that does not fit
  crates.io's size cap), zero panics in 50k adversarial iterations against
  vt100's 1,437 (2.87%), +1.0 MiB binary and +5 crates. Distribution is
  **vendored prebuilt static archives at a spyc-owned pinned ghostty commit**,
  measured at 0.59 MiB gzipped per target — ~2.4 MiB for the four release
  targets against crates.io's 10 MiB cap, so `cargo install spyc` keeps working
  with no Zig on the user's machine. FFI is isolated in a new `spyc-vt-sys`
  crate, per this log's existing scope for unsafe. **Every figure in this entry
  was measured at a ghostty commit that cannot ship** — see the next entry.
  MSRV is *not* expected to move: the spike's "1.88 → 1.90" was the published
  `libghostty-vt` crates' own `rust-version`, and spyc does not inherit it
  because it writes its own bindings (the published ones are ABI-incompatible
  with the shipping constructor, which is the reason for writing them).
  `spyc-vt-sys` declares spyc's 1.88 and the CI MSRV job proves it; if the FFI
  turns out to need more, that is a decision recorded here, not a silent bump.
  **Why 2.2 and not 3.0, which is what the spike recommended:** #34's engine
  half is already 2.2 scope, the incumbent cannot be fixed on its own
  timeline, and landing the engine now buys a full release of daily dogfood
  soak *before* 3.0 makes screen reconstruction load-bearing. Adoption is
  staged across seven PRs; vt100 stays selectable for 2.2 as the fallback and
  its removal is filed for 2.3 triage.
- **The engine adoption is contingent on a measurement gate, because the
  measured figures are not from the shipping configuration** (2026-09-04).
  Every ghostty figure in the spike was taken at ghostty `f4c68d65`, chosen
  because it is ABI-compatible with the published bindings — and at that
  commit `max_scrollback` is **inert**, so the retained history saturated at
  ~840 rows regardless of the budget. That commit cannot ship. The shipping
  pin postdates the scrollback-limits refactor (`03d5fa26` moved limits to
  `terminal_set`; `main` splits them into `SCROLLBACK_MAX_BYTES` /
  `SCROLLBACK_MAX_LINES`), and at that pin the spike's numbers are unverified.
  The gate: the harness is re-run at the shipping pin and must show a
  functional scrollback budget, zero panics over ≥50k `fuzz_diff` iterations,
  re-graded rehydration, the two known ghostty emit bugs re-checked, and
  throughput and memory re-measured — appended to the spike report as a dated
  addendum, never a rewrite. **If the re-run materially degrades rehydration
  fidelity or the panic count, adoption does not proceed** and the series stops
  after the profile-comment correction. Feasibility was probed before the
  series opened and holds: at `main` the two-scalar constructor round-trips
  geometry, and `OPT_SCROLLBACK_MAX_LINES` retains 9,883 of a configured
  10,000 rows (98.8%) — **but only with the byte limit removed**, since a
  default byte cap otherwise binds first and truncates history to ~840 rows
  irrespective of the line limit. Which fixes the budget mapping as a decision
  rather than a conversion: **spyc budgets in rows, so it sets the line limit
  to its row budget and removes the byte limit.** Page-granularity pruning
  makes the limit an estimate, so the contract is "approximately respected",
  never equality.
- **The engine gate passed at the shipping pin, with two figures corrected and
  one improved** (2026-09-04). The harness was re-run at ghostty
  `1f5bb5769fbb5e717546073d33d3985604a315b2` through `spyc-vt-sys` — the same
  bindings and vendored archive production links — and the results are appended
  to `docs/archive/VT_ENGINE_SPIKE.md` as a dated addendum. Zero panics over
  50,000 fuzz iterations (vt100: 1,437). Fidelity unchanged at 20/26 exact
  parity. The scrollback budget works at the shipped configuration: realistic
  content retains 9,658 of 10,000 rows against a floor of budget-minus-one-page,
  and a pathological stream demonstrably binds the byte valve.
  **Improved:** the pin carries a snapshot API that did not exist at the
  measured commit, and it beats the VT formatter on every fidelity axis —
  100% rows, cells, attributes, cursor, alt-screen and **100% of scrollback**,
  against the formatter's 98%-at-one-row-shift; the continuation round trip
  survives a snapshot cut mid-escape-sequence. So 3.0 attach consumes the
  snapshot API, and the formatter's remaining one-row viewport offset is off the
  critical path. Snapshots are **transport-only — same binary, same pin**:
  version 1 carries no binary-compatibility guarantee, though the versioned
  envelope and per-record CRC32C make a stale or corrupt snapshot detectable and
  discardable rather than misparsed (measured: truncated, CRC-corrupted and
  unknown-version streams all refuse to decode). `PROJECTS_PLAN.md` question 7
  inherits that sentence. **Corrected:** throughput is **2.0×** the incumbent,
  not the 3.7× first recorded — the shipped archives are `ReleaseSmall` because
  five `ReleaseFast` archives gzip to ~16.1 MiB against crates.io's 10 MiB cap,
  so ~1.5× throughput is the priced cost of `cargo install` needing no Zig.
  And memory is **not** parity, in ghostty's favour: at a full 10,000-row budget
  vt100 costs 26.62 MiB/pane against ghostty's 6.94, because vt100 allocates its
  grid eagerly at 32 B/cell regardless of content. The earlier parity reading
  compared ghostty's 9.64 MiB *ceiling* against vt100's *usage at 3,988 rows* —
  a cap against a measurement, at different row counts. The adoption case never
  rested on memory, but the figure now points the way it actually points.
- **The engine's threading resolution is deliberately still open** (2026-09-04).
  The bindings' `Terminal` is `!Send` — a conservative binding choice, not a
  C-library constraint — while spyc's `Pane` holds `Arc<Mutex<vt100::Parser>>`
  and parses on a dedicated worker thread. Two options: confine the terminal to
  its worker and pass snapshots or dirty regions out (the actor shape, which
  ghostty's `begin_update`/`end` plus `Dirty::{Clean,Partial,Full}` may make a
  restructure with a payoff, since those map onto `needs_draw`'s reason codes),
  or `unsafe impl Send` in `spyc-vt-sys` justified line-by-line against the C
  API's documented threading contract at the pin, behind a `SPYC-TRAP` anchor
  because its failure mode is silent UB. Both get priced before either is
  coded, the actor shape is preferred if costs are comparable, and the choice
  is recorded here when made rather than inferred from the diff.

- **The threading resolution: `unsafe impl Send`, with the render path moved
  onto ghostty's render state** (2026-09-05). Priced, as the entry above
  required, and the measurement collapsed the question rather than answering
  it. Reading a frame by coordinate costs 80.0 us at 24x80 (two `grid_ref`
  lookups per cell, since style and text resolve separately); reading it
  through `ghostty_render_state_*` costs 19.3 us, **4.15x cheaper**, with both
  sides computing the same fields — an earlier comparison that let the render
  state skip `wide` reported a flattering 7x and was wrong.

  What decided it is not the speed but where the lock sits. `begin_update` is
  the only call that touches the terminal, which the C API documents as its
  purpose: "callers that synchronize access to the terminal state (e.g. with a
  lock shared with an IO thread)" hold the lock for that call alone. The pane's
  lock window therefore stops being a whole frame walk and becomes one call.
  With it that small, the actor shape buys nothing measurable and costs a
  message protocol and a copy — **and it would not even remove the `unsafe`**,
  because the main thread still calls `begin_update` on the terminal, so the
  handle crosses threads either way. The actor was preferred if costs were
  comparable; they are not comparable, they are the same cost plus machinery.

  Soundness is argued against the C API's own words — it asks for
  serialization, never for thread affinity — under the `ghostty-terminal-send`
  trap anchor in ARCHITECTURE.md, which also records what would break it.

- **`[pane] engine` is not shipped with the flip** (2026-09-05). The staging
  table listed a config key selecting the engine; it is deferred to
  [#453](https://github.com/Tripstack-Corp/spyc/issues/453), which was already
  the triage on whether vt100 stays selectable. Two reasons. Runtime selection
  means an enum over both engines with delegating impls and the choice plumbed
  through `Pane::spawn_with_env`, so every future change to the seam pays for
  two engines. And the evidence for needing the hatch got weaker: the flip is
  green across the whole suite — 2,483 tests including the `insta` snapshots
  and the widget attribute tests — which is what the strangler-fig seam was
  built to make possible. The escape hatch today is a one-line revert of the
  `PaneEngine` alias, which is what the seam was for.

- **vt100 is removed, and `[pane] engine` never exists** (2026-09-05, decided;
  executed after 2.2 tags). [#453](https://github.com/Tripstack-Corp/spyc/issues/453)
  was scoped as a 2.3 triage on whether the fallback survives a release. It is
  decided now, deliberately, because the decision does not actually depend on
  the soak.

  **Why a second engine cannot stay honest.** The seam becomes ghostty-shaped
  the moment 3.0 consumes the snapshot API. Rehydration through
  `ghostty_snapshot_*` graded 100% on rows, cells, attributes, cursor, alt
  screen and scrollback, against the VT formatter's 57.3% exact — that is the
  mechanism 3.0 is built on. vt100 cannot satisfy it in any form: its entire
  rehydration surface is `state_formatted()`, the visible screen plus four
  input modes, with no scrollback at all. So the seam would grow a method one
  engine implements and the other stubs, and a stub that compiles is a lie the
  type system endorses. Better to remove the impl than to keep a contract only
  one side can honour.

  **Why the deletion still waits for the tag.** It lands as the first commit
  after 2.2 tags, not before. Through the release `engine_vt100.rs` stays
  compiled and covered by the seam's contract suite, so reverting the
  `PaneEngine` alias remains a genuine one-line escape hatch for the soak
  window rather than a leap onto untested code. That is what the shared
  conformance suite is for: five contract tests, run against both impls, so the
  fallback is exercised on every push for as long as it is the fallback. #453
  stays open until the deletion PR merges.

  A pin *revert* remains the cheaper escape from a bad pin bump either way, and
  that one survives the removal.

  **Done** (2026-10-16, the first change after v2.2.0): `engine_vt100.rs`, the
  `vt100` dependency and the seam's vt100-only `copy_pads_blank_cells` are
  gone, and the conformance suite runs against the one engine. The htop
  comparison against vt100, which caught the background-colour-erase bug, is
  kept as a golden taken while the two engines agreed cell for cell.

- **2.2 ships its full scope rather than an early engine release**
  (2026-09-29). The alternative was considered at a point when the engine and
  three other items were on `main` but none of the projects-prep had started:
  tag 2.2 on what had merged and move the rest to 2.3. It was declined. The
  plan exists so that 2.3 "starts on an approved design rather than a
  refactor", and an engine-only 2.2 would ship neither the prerequisites nor
  `PROJECTS_PLAN.md`. That hands 2.3 the refactor-plus-design load the plan was
  written to avoid. Everything already merged ships with 2.2, including work
  the plan never scoped such as the pager's outline folding (#439), so nothing
  is held back or reverted to keep the release on-theme. Two costs are accepted
  knowingly. Users stay on 2.1.1 until the tag, so until then the engine soaks
  only through dogfooding on `main`, not in a release. And #453's vt100
  deletion waits for the same tag, so seam changes keep paying for two engines
  until 2.2 ships.

- **A project's startup tabs run only after a consent bound to the exact
  list** (2026-09-29). #482 honoured `[pane] tabs` from the untrusted
  project-local `.spycrc.toml`, which ran a cloned repo's commands at launch
  with no keypress. #494 closed that by ignoring a project's tabs, and this
  replaces that stopgap with the answer a repo-defined tab set needs. At launch
  spyc lists every command in a pop-up. `y` approves, `n` declines, and `Esc`
  skips for now; no other key answers, so a reflexive `Enter` can't approve a
  command. An approved list replaces the user's own. Three choices were made
  deliberately:
  1. **The answer binds to content, not to the project.** It records each
     command and cwd in order, and a changed list asks again. A per-project
     yes would let a `git pull` swap the commands under an old approval,
     which is the hole in a different form. This is `direnv`'s rule, and a
     `SPYC-TRAP` guards it.
  2. **There is no default answer.** The hook-consent popup's `[Y/n]` shape
     fits writing a config file. It is the wrong one for running a command.
  3. **Display is sanitized.** Control and invisible characters are escaped,
     whitespace padding collapses, and very long commands show a count of
     what's hidden, so what the user reads is what would run.

  `PROJECTS_PLAN.md` (#492) still decides what a project definition holds.
  This settles only how a repo-declared command earns the right to run.

- **Pane attribution ships; per-pane root narrowing is dropped**
  (2026-09-30). #507 built the transport the third F1 constraint above was
  waiting on: the `spyc --mcp` proxy names its `SPYC_PANE_ID` in `initialize`,
  and the connection binds to that tab if a live one has the id. It is used for
  what attribution is good at. `get_spyc_context` adds the caller's own tab as
  `pane`, and `report_status` and the scope tools default to that tab. It is
  not used for the narrowing F1 called the target design, for two reasons,
  either of which is enough:
  1. **It restricts nothing.** The id comes from an environment the agent
     controls, so narrowing stops an accident and never an attempt, as
     SECURITY.md says. And F1's first constraint names what an over-tight set
     buys: the rejected call goes to an unscoped `Bash rg`.
  2. **It breaks the ordinary workflow.** An agent in the main checkout works
     in worktrees it created, passing each as `root`. Its pane's worktree is
     the main checkout, so narrowing rejects exactly those calls unless spyc
     also tracks which worktrees each agent made, which is machinery with no
     security return.

  The durable-session horizon doesn't change this. A daemon keeps one uid on
  one machine, so the id stays forgeable. Agents working unattended while no
  client is attached make containment more tempting, and the answer is still
  OS-level isolation: a separate uid, a container. Remote support, when it
  comes, rides SSH rather than a custom protocol, so SSH authenticates the
  client and the host is still one uid. The boundary worth designing then is
  who may attach, and pane attribution isn't that either.

- **The agents' MCP entry names no spyc, so there is nothing to take over**
  (2026-09-30). #22 asked for the second spyc in a directory to prompt before
  taking MCP from the first. The takeover existed only because the one entry
  in a directory's agent config pinned whichever spyc wrote it last, and that
  pin outranked the socket each agent's pane already carried. So the last
  writer received every new agent there, the other spyc's included. The entry
  now pins nothing and the pane's own env decides, so each spyc keeps its own
  agents and the prompt has nothing to ask. Codex strips the environment it
  gives an MCP server, so its entry lists the two names to pass through
  (`env_vars`). This was probed against codex, agy and Claude before the change
  rather than assumed. An org-deployed `managed-mcp.json` already had this
  shape, which is why the bug never appeared under one. Removing the entry is
  now refcounted like the status hooks, so only the last spyc out removes it.
  The alternative, a prompt at agent launch, would have kept one owner per
  directory and still sent the losing spyc's new agents to the winner.
- **`PROJECTS_PLAN.md` gates 2.3, not the 2.2 tag** (2026-10-02). The
  2026-09-29 entry declined an engine-only 2.2 because it would ship neither
  the prerequisites nor `PROJECTS_PLAN.md`; the bar it set was shipping the
  doc. The plan's own exit criterion puts approval "before 2.3 opens", but its
  progress note said the tag waited for all of it, so the two disagreed about
  which gate it was. The weaker one wins. Every line of 2.2 code is on `main`,
  and the engine's case for landing in 2.2 is soak, which is worth more with
  crates.io users on it than with one daily driver. Holding the tag on a
  design review adds nothing to the code under it. The doc ships authored and
  in review, and 2.3 opens only once it is approved.
- **`PROJECTS_PLAN.md` approved** (2026-10-12), and with it the three questions
  review had left open. The saved file is a *manifest* in the design and the
  code, and the UI keeps saying session: the 2026-09-04 entry reserves "session" for
  agent conversations, but renaming words daily users already know is its own
  change, and nothing in 2.3 needs it. The attention jump is `Tier::Meta`, so
  `^a !` reaches it from an agent pane in two keys as well as `Space !`; it is
  the one project key a user reaches for from inside an agent, which is what a
  both-prefixes tier is for. Moving agent MCP entries and status hooks into
  each agent's user scope is
  [#619](https://github.com/Tripstack-Corp/spyc/issues/619), after 2.3: it
  changes what an agent started outside spyc sees, which wants a decision of
  its own.
- **#619 lands in 2.2, and agent wiring moves to user scope** (2026-10-12),
  overriding the timing above. spyc writes an agent's `spyc` MCP entry and
  status hooks once, into that agent's own configuration, after one `[Y/n]` per
  agent at its first launch; nothing goes into projects, and nothing is removed
  at exit. The per-directory writes it replaces needed per-project consent,
  refcounted cleanup across instances and crash sweeps, missed shell tabs that
  `cd` elsewhere, and asked codex users to trust spyc's hooks once per project.
  An agent spyc didn't launch now gets no tools, because the entry starts in
  every session of that agent; a codex session on the shared daemon keeps
  discovery by its directory, since spyc can't tell whether it launched it.
- **2.3 ships on Projects alone, and UX 2.0 moves to 2.4** (2026-10-21).
  Projects (#99) is complete: one process holding several projects, attention
  across them, per-project config files, and recovery that restores every
  project or reopens one closed lately. It is the largest change since 2.0, and
  daily users soaking it in a release candidate is worth more than another
  design on top of it before the tag.
- **3.0's durable sessions are a jar per pane, not the daemonized monolith**
  (2026-11-12), superseding the 2026-09-04 entry's shape, which stays as
  written. The monolith kept every PTY in one long-lived spyc, so upgrading
  or crashing that spyc still ended every program. A `spyc-jar` per pane owns
  one PTY and outlives spyc; it replaces its own binary in place, so neither
  an upgrade of spyc nor of the jar ends an agent's turn. spyc runs in a jar of
  its own to outlive its terminal, and stays one MVU process: a separate MCP
  daemon was rejected, since splitting the Model needs a protocol between the
  halves. "One attached client" becomes one owner per pane, with read-only
  readers (the keyboard lease, taking over and sharing come later, through the
  jar upgrading itself). The jar is spyc's own crate and binary, shipped with
  it, with a private protocol and no standalone tool. Version 1 froze on this
  date after a six-stage spike measured it on macOS and Linux
  (`docs/architecture/jars/decisions.md`, `docs/archive/PANE_JAR_SPIKE.md`), reopened on
  2026-11-15 for the upgrade step, and froze again on 2026-11-24. The
  competitive review's "resilient autosave, not a daemon" is superseded with
  it: the objection was a daemon fighting the single-process MVU core, and a
  jar leaves that core whole.
- **3.0's goal and sorting rule** (2026-12-04). Jar protocol version 1 ships in 3.0 stable enough that it doesn't change for a long time, and everything else in 3.0 serves that: spyc can be replaced while its jars run, a released jar can't. An issue blocks rc.1 (3.0.x) if it touches the permanent surface of any process of ours that keeps running across a spyc upgrade and can't be replaced while the user's program runs (the jar, the MCP proxy in a jarred agent, the attach client), gets more expensive after the tag (a saved format, the first crates.io publish), can lose or duplicate a user's work, or is a test that fails under load (until it passes the loaded series, its cause shown first wherever it lies, and a cause in the test fixed, never excluded). Otherwise it goes to 3.0.1. 3.1 is for features and the removal of running without jars. No known gap on that permanent surface is accepted without the owner's ruling. Any change to version 1's bytes or its frozen text needs the owner's ruling first, and after rc.1 the protocol changes only for a defect an rc finds. `docs/archive/RELEASE_3_0_CHECKLIST.md` has the rule in full.
- **The documentation and comment sweep blocks rc.1** (2026-12-05). Before rc.1, the user pages and design docs are read against the code, and every comment is rewritten for a reader who wasn't there: it says what the code does and why, points only to a GitHub issue or PR, a `SPYC-TRAP` slug or a doc section, and carries no campaign label (S4, R30a, "slice X") or review history. A guard enforces it. `docs/archive/RELEASE_3_0_CHECKLIST.md` has the item in full.

## Doc map

| Doc | Role |
|---|---|
| `ROADMAP.md` | This file — strategy, the 2.2, 2.3, 2.4 and 3.0 arcs, non-goals, decisions log. |
| [GitHub Issues](https://github.com/Tripstack-Corp/spyc/issues) + [roadmap board](https://github.com/orgs/Tripstack-Corp/projects/1) | The live backlog — features, fixes, ideas; labeled + milestoned. |
| `docs/archive/BACKLOG_DRAFT_NOTES.md` | Archived raw intake backlog — open items migrated to Issues (2026-07); kept as history. |
| `CHANGELOG.md` | Shipped history (git-cliff, conventional commits). |
| `AGENTS.md` | The canonical agent guide: architectural contract (MVU invariants), module map, conventions. |
| `CLAUDE.md` | One-line `@AGENTS.md` import (Claude Code entrypoint). |
| `ARCHITECTURE.md` | Deep stable design decisions. |
| `DESIGN.md` | UI design language (theme, components, glyphs). |
| `FEATURES.md` | User-facing feature reference. |
| `CONFIGURATION.md` | Config reference (`.spycrc.toml`, notifications, keymap DSL, Lua). |
| `docs/RELEASE_ENGINEERING.md` | The launch operating manual — release streams, CI, signing, Homebrew, org setup. |
| `docs/BRAND.md` | Brand & identity — the name story, palette, voice. |
| `docs/AGENT_ORCHESTRATION.md` | How the agent activity-dots / notifications / session-resume / scope registry fit together (living reference). |
| `docs/archive/CODEX_SUPPORT_PLAN.md` | Archived — Codex parity (A1–A6) and the session HUD (B1–B3), shipped for 2.2. Its open items moved to [#1108](https://github.com/Tripstack-Corp/spyc/issues/1108). |
| `docs/archive/PROJECTS_PLAN.md` | Archived — the 2.3 Projects design, approved 2026-10-12 ([#492](https://github.com/Tripstack-Corp/spyc/issues/492)): the per-project state inventory, one MCP socket answering per project, the recovery manifest, the `Space` keys, the `projects` segment, attention across projects, and what an attach snapshot carries. #99 built all eight of its steps, and closed on 2026-10-21. |
| `docs/archive/UX_2_0_PLAN.md` | Archived — the 2.4 UX design, approved 2026-10-26: one object model and hit-test, a menu per object projected from `Action` with each entry's key shown, Makefile targets run in the live pager, and fading key hints. Absorbed `CLICKABLE_MENUS_PLAN.md` as its slices 1–2. Its slices landed on `main` for 2.4, #880–#962. |
| [`docs/drafts/PLAN_3_1.md`](docs/drafts/PLAN_3_1.md) | Draft — the 3.1 plan: what a user gets, what is decided, the order in three stages, every issue on the milestone and what is left for 3.2. |
| [`docs/drafts/PERFORMANCE_3_1_PLAN.md`](docs/drafts/PERFORMANCE_3_1_PLAN.md) | Draft — the 3.1 performance work, P1 to P16: what is slow, the change and its test. `PLAN_3_1.md` places each item. |
| [`docs/drafts/GIT_REVIEW_WORKSPACE_PLAN.md`](docs/drafts/GIT_REVIEW_WORKSPACE_PLAN.md) | Draft, unscheduled: connected Git review, project/worktree context, comparison semantics, MCP reads, delivery slices. Written as a 2.3 candidate; 2.4 shipped part of its Compare step (`gm`, `:diff` and `git_diff` since the base). |
| `docs/archive/pane-identity-transport-proposal.md` | Archived — option B shipped in #507 ([#491](https://github.com/Tripstack-Corp/spyc/issues/491)): the pane id goes in the MCP `initialize` handshake. Per-pane roots are dropped (decisions log, 2026-09-30). |
| `docs/archive/VT_ENGINE_SPIKE.md` | Archived — the engine spike report plus its dated addenda through the 1.0.0 pin: the evidence behind the libghostty-vt entries in the decisions log. Appended to, never rewritten. |
| `docs/archive/CLICKABLE_MENUS_PLAN.md` | Archived — the proposal to make the which-key popup clickable (#478). Absorbed into `UX_2_0_PLAN.md` as its slices 1–2, and archived in its slice 0 when that plan was approved (#881). |
| `docs/archive/AUTO_APPROVAL_PLAN.md` | Archived, not built — [#57](https://github.com/Tripstack-Corp/spyc/issues/57) closed as not planned once Claude Code shipped its own auto mode. |
| `docs/drafts/PATH_HANDOFF_PLAN.md` | Split — Option A shipped for 2.2 ([#9](https://github.com/Tripstack-Corp/spyc/issues/9)); the rest stays exploration ([#59](https://github.com/Tripstack-Corp/spyc/issues/59)). |
| [`docs/JAR_PROTOCOL.md`](docs/JAR_PROTOCOL.md) | What a `spyc-jar` is and promises, in brief ([#1099](https://github.com/Tripstack-Corp/spyc/issues/1099)). Its details are in `docs/architecture/jars/`: use cases and a verdict per requirement, a jar's lifetime, who may connect, version 1's wire format with byte fixtures, frozen 2026-11-24, and the owner's decisions. |
| [`docs/archive/PANE_JAR_SPIKE.md`](docs/archive/PANE_JAR_SPIKE.md) | Archived — the staged spike that proved the jar, stages 0b to 6, and the freeze. |
| [`docs/archive/JAR_PRODUCTION_PLAN.md`](docs/archive/JAR_PRODUCTION_PLAN.md) | Archived — the plan that took the jar to production, approved 2026-11-12 and revised 2026-11-15 for the upgrade step, with the owner's decisions. |
| [`docs/archive/JAR_UPGRADE_BRIEF.md`](docs/archive/JAR_UPGRADE_BRIEF.md) | Archived — the brief for the jar's upgrade step, built before version 1 froze again on 2026-11-24. |
| `docs/archive/multi-question-bug-investigation.md` | Archived — the investigation record for an agent pane going deaf to input, an open bug tracked as [#1107](https://github.com/Tripstack-Corp/spyc/issues/1107). |
| `docs/archive/LAUNCH_PLAN_2_0.md` | Archived — the 2.0 distribution/launch plan, every gate closed, plus what never shipped. |
| `docs/archive/PANE_STARTUP_TABS_PLAN.md` | Archived design: startup pane tabs, shipped on `main` for 2.2 (#482, closing [#58](https://github.com/Tripstack-Corp/spyc/issues/58)). Its deferred half, true multi-split, stays deferred. |
| `docs/archive/ARCHIVE_BROWSING_PLAN.md` | Archived design — navigate into zip/tarballs with full editing; shipped v2.1.0, [#149](https://github.com/Tripstack-Corp/spyc/issues/149) closed. |
| `docs/archive/native_scroll_plan.md` · `docs/archive/mouse_selection_plan.md` | Archived designs — the mouse suite, shipped v2.1.0. Neither was amended as it was built; the banners name what diverged. |
| `docs/archive/pasted-image-preview-plan.md` | Archived design — paste capture, image preview, the `^a g` gallery; shipped v2.1.0. |
| `docs/archive/2.1-release-notes.md` · `docs/archive/2.2-release-notes.md` | Archived — the human-facing 2.1 and 2.2 notes. |
| `docs/archive/V2_2_PLAN.md` | Archived — the 2.2 scope, sequencing and exit criteria, the plan behind "Road to 2.2"; 2.2 shipped as v2.2.0. |
| `docs/archive/TESTING_STRATEGY.md` | Testing strategy & guidelines (coverage, anti-"test theater", proptest/cargo-fuzz, AI-testing rules). Campaign complete — 8 clusters, June 2026; kept as the how-we-test reference. |
| `docs/archive/V1_60_PLAN.md` | Archived design — CounterTop multi-instance hub. Parked as an architecture; the multi-project goal it targeted is reopened for 2.3 on the monolith route (see the decisions log). |
| `docs/archive/V1_70_PLAN.md` | Archived design — Mise en Place typed addressability + crate split. Speculative; MCP already covers the basics. |
| `docs/archive/engagements/` | Engagement briefs and deliverables (the review-remediation and cleanup rounds) — which PR closed which finding. |
| `docs/COMPETITIVE_REVIEW.md` | Competitive review + GTM, the hub: the landscape, what users love, unmet needs, positioning, go-to-market and next moves. Each tool has its own page under `docs/competitive/` (§1a herdr to §1k novadeck: the agent managers, the file-manager lane's Yazi and lf, and the session layer). Refresh a page on its tool's next major. (Standalone Yazi original archived at `docs/archive/YAZI_COMPETITIVE_REVIEW.md`.) |
| `docs/archive/` | Shipped plans, kept as historical record. |

> **Note on pending plans:** `PATH_HANDOFF_PLAN` predates the MVU
> decomposition — its design holds, but `src/app/mod.rs:NNNN`-style file
> pointers resolve nowhere; re-resolve them against the current module layout
> when picking it up. It carries that warning in its own header.
