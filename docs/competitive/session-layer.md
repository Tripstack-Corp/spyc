# 1f. The session layer — Superlogical and zmx (2026-09-04)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

A second wave forming under the manager category: not agent managers at all,
but the **session layer** those managers sit on. Recorded here because it is
the closest thing to a structural challenge spyc has, and because it sharpens
the thesis by contrast rather than by overlap.

> **Provenance.** Unlike [§1a](herdr.md)–[§1e](lf.md), this section was not produced by the mine-and-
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

## Update (2026-11-03): Rex is in beta, and its status escape spread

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

## Update (2026-12-21): boards built on Rex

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
now expected: a herdr user says herdr has one, iTerm2 has its Cockpit ([§1j](iterm2.md)), and
Rex users build their own. spyc has the order and the data (`Space !`) but not
the board; [§3](../COMPETITIVE_REVIEW.md#3-unmet-needs--roadmap-ranked), need 2, lists what to take, filed as #2424 to #2429.

## Update (2026-12-23): Rex is public, and has a file viewer

**Rex opened to everyone on 2026-12-03**
([update](https://www.superlogical.com/updates/rex-available-to-everyone)), after two months of beta: no
waitlist, no account, and "free and always will be". Rex for macOS and iOS and
the Linux, FreeBSD and Windows servers are out; Rex for Windows is in alpha and a
native Linux client is planned. It is still closed source: the `superlogical` GitHub
organization has no public repositories. That answers what the 2026-11-03 update
said to watch.

**Its preview channel now has a file browser and a file viewer**, the first parts
of Rex that handle files, which is spyc's own ground. The browser came in Rex Server
1.1.0-preview.1 (2026-12-18) and the viewer in 1.1.0-preview.2 (2026-12-21). They
are "blocks": they draw on a character grid with no pty or shell behind them, and
are built on an SDK that isn't documented yet; Superlogical says it will be public. The Rex column
comes from its changelog and from Mitchell Hashimoto's demo of 2026-12-21; Rex
was not run for this review. Superlogical calls the features experimental, and
its docs don't cover them yet.

| | Rex (preview) | spyc |
|---|---|---|
| Text | yes | yes, with syntax highlighting and search |
| Hex | yes, of any file | a binary file's first 64 KiB |
| JSON | laid out and coloured | the same, and `m` shows it as written |
| CSV and TSV | a table; the demo pages through 150,000 rows | plain text (#288, #291) |
| Pictures | yes, and turns a phone photo upright from its EXIF data | yes, but doesn't read the EXIF orientation (#2484) |
| zip, tar, tar.gz | lists what is inside | walks in as a directory, opens members, writes changes back |
| Markdown, Mermaid diagrams | not mentioned | rendered |
| Git diff, show and blame | not mentioned | yes |
| Viewer per file type | `open.handlers`, by type | no (#2485) |
| Dragging files | in and out, and between machines | no (#83, #913) |
| What an agent can ask | the selected file; every browser and viewer key is also a method | the cursor, picks, filter and worktree over MCP, with tools to move the cursor, pick, filter and read a file |

**Escape codes in a file.** The demo opens a file of escape codes and shows them
made harmless. spyc was tested for the same on 2026-12-22, on a development build
from before 3.0.0: files, a file name and command output full of hostile codes
(clipboard writes, title changes, links, screen clears, queries), with every byte
spyc sent to the terminal scanned. No escape code got through the pager, a `!`
capture or `cat` in a shell tab. The test also found two faults: the pager drops hidden
characters without marking them, and lets a text-direction character in a file's
name through to its title (#2487); and a text file with one byte that isn't UTF-8
wouldn't open (#2486, fixed for 3.1).

**What it means for spyc.** Rex is no longer only a layer beneath: it is growing
a file manager, and its agents can ask it which file is selected, which is the
kind of context spyc's MCP server gives. spyc is well ahead on what a developer
reads (Markdown, diffs, blame, archives) and behind on tables, photo rotation,
choosing a viewer and dragging files. CSV tables are the largest gap. #288, #291
and #2484 to #2487 are in the 3.1 milestone; #83 and #913 have no milestone.
Next to watch: the browser and viewer reaching Rex's stable channel, a documented
SDK, and the graphical blocks and web browser the demo promises.

## Sources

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
- **Rex's file viewer (§1f update, 2026-12-23):** Superlogical's
  [Rex is now available to everyone](https://www.superlogical.com/updates/rex-available-to-everyone)
  (2026-12-03) · the [Rex changelog](https://www.superlogical.com/rex/changelog)
  (Rex Server 1.1.0-preview.1 to preview.4, Rex for Mac 1.0.2-preview.1) ·
  "Rex: The First Non-Terminal Blocks"
  ([video](https://www.youtube.com/watch?v=0alUVbKHQbw), 2026-12-21), read from
  its transcript · `gh api orgs/superlogical` (no public repositories).
