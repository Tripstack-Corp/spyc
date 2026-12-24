# 1l. T3 Code — one app over every agent, and it owns the conversation (2026-12-24)

Part of the [competitive review](../COMPETITIVE_REVIEW.md).

[T3 Code](https://github.com/pingdotgg/t3code) — *"The open-source control plane for coding agents"*
([t3.codes](https://t3.codes)). T3 Tools, Inc.; Theo Browne's company, which also makes T3 Chat.
TypeScript throughout: a Node server, a web app, an Electron desktop app and React Native phone
apps. **MIT** for the source, with a separate trademark policy that keeps the name and icons. The
repository dates from 2026-02-08. On 2026-12-24 it stands at **110,021★ and 18,221 forks**, with
1,884 contributors (anonymous ones included) and 23,230 commits on `main`: 6,748 in November and
7,745 in the first 23 days of December. Stable is v0.1.17 (2026-12-19), and nightlies come out
several times a day. The tracker holds 2,014 open issues against 12,930 closed, and 3,364 open pull
requests. Its `AGENTS.md` claims "over 500,000 users".

It is second here only to Orca in stars ([§1h](orca.md), 134k a month earlier) and has twice its
forks.

> **Provenance.** Counts from the GitHub API on 2026-12-24 (`repos/pingdotgg/t3code`, the `Link:
> rel="last"` page counts for contributors and commits, `search/issues`, `search/commits`,
> `/releases`). The source was read in a shallow clone at `6994b011d2b8` (2026-12-23), 41,329 files:
> the README, `AGENTS.md`, `TRADEMARK.md`, the user guides for messages, threads, diffs, the
> terminal, subagents, workflows, permissions, Claude, handoffs, outside agents and telemetry, the
> architecture and provider notes, and the code for storage, retention, search and the Claude
> adapter. **T3 Code was not installed or run**, so what follows is what its documents and code say,
> and what its users say. HN items come from the Firebase item API, issues from `gh`.

## What it is

A server runs on the machine that holds the code. Desktop, web and phone clients connect to it and
all show the same threads. The server starts each agent and shows its work in T3 Code's own
interface, so the user never sees the agent's.

- **Agents through their protocols.** Claude Code, Codex, OpenCode, Grok Build, Antigravity, Kiro,
  Pi, Muse Code, fx, and any agent that speaks ACP. Each has an adapter that says what the agent can
  do (steer, fork, rewind, which permission modes), and the interface follows that. "T3 Code is not
  a harness on its own", its guide says: it needs an agent installed and signed in.
- **It owns the conversation.** Threads live in a local SQLite database, as events plus the tables
  built from them. That makes a thread independent of its agent: a user can change provider in the
  middle, rewind to an earlier message, fork, open a side chat, or quote a passage of a reply into
  the next prompt. Rewind is on web and desktop, where the agent supports it, and takes the files
  back too only in a worktree no other thread is using.
- **History that can be searched.** The command palette searches titles, branches, pull requests and
  messages. The index covers finished replies and what the user wrote, not tool calls, reasoning,
  subagents, side chats or archived threads. It matches text; no embeddings were found in it. Agents
  get two tools: `t3_thread_search` returns short snippets, and `t3_thread_read` reads a thread a
  page at a time.
- **Trimming.** Very long tool input and output is shortened as it is saved (128K characters for
  each piece of text, start and end kept). An opt-in Labs setting, off by default, goes further once
  the database passes 1 GiB: tool calls, output and reasoning go after 30 idle days (2 for
  subagents). "Messages, answers, plans, failed steps, checkpoints" stay.
- **Moving between agents.** On a change of provider, the new one gets a selection of the history,
  16,000 tokens by default: the first request, the recent turns and what the commands gave. The rest
  is named, and the agent can read it with the thread tool.
- **Agents that use T3 Code.** Its MCP server lets an agent delegate a task to another provider, in
  another worktree or on a linked machine; start, message, wait for and stop threads; schedule
  tasks; drive a browser; and ask the user for a secret that stays out of the chat. A delegated
  agent can't exceed its parent's permission mode. Agents outside T3 Code can connect with OAuth.
- **Attention.** A sidebar where a thread is settled, snoozed, pinned or archived. A thread settles
  itself after 7 idle days, or when its pull request merges or closes.
- **Git.** A worktree per thread, turn and branch diffs, line comments that collect in the prompt,
  and pull requests on several hosts.
- **Prompts.** A stash of up to 100 drafts, recall of earlier prompts in a thread, links that open a
  filled-in draft without sending it, and `:skill-name`, which types a skill's text for editing.
  Nothing in the user guide describes a library of saved, named prompts.
- **Also:** TypeScript workflows (Labs), voice, a browser and device simulators, guest links, a
  terminal with 5,000 lines of scrollback, and enterprise policy.

It is free. Its connection service, T3 Connect, allows three machines, and more with a paid T3 Chat
account.

## What users actually say (verified)

Praise for T3 Code is easy to find on HN since November, and some of it comes from people who worked
in a terminal:

> "I used the terminal for a long time, and the recent updates of Claude Code are really good, with
> a lot of room to customize. But the real productivity boost, and a more advanced workflow, came
> after I started using T3 Code." — hawaiih1,
> [50656071](https://news.ycombinator.com/item?id=50656071)

> "I love a fancy terminal multiplexer and Rex is the fanciest one I’ve used but after using T3 code
> I’m having a hard time going back to TUIs. Native latex rendering and being able to see plots and
> interactive html right in my chat session has been a game changer. However if Rex offers a
> compelling solution there, I would switch over right away." — galoisscobi,
> [50750801](https://news.ycombinator.com/item?id=50750801)

> "If their terminal was a bit better I might even forgo a terminal emulator altogether." — dlisboa,
> [51024322](https://news.ycombinator.com/item?id=51024322)

The other reasons are several subscriptions in one place, the phone, and a sidebar that lets
finished work go:

> "Honestly, we all end up with more than 1 subscription (I currently have 4, from different labs).
> So juggling 4 apps became unreasonable." — leojuriolli7,
> [50938414](https://news.ycombinator.com/item?id=50938414)

> "I ended up "switching" to t3code just to get a proper mobile experience." — nameiscubanpete,
> [51001483](https://news.ycombinator.com/item?id=51001483)

> "The sidebar is the best in the business, it's so nice to be able to settle/snooze threads." —
> kristofferR, [50540183](https://news.ycombinator.com/item?id=50540183)

The criticism sorts four ways:

- **Telemetry.** The complaint that drew most is
  [#4123](https://github.com/pingdotgg/t3code/issues/4123) (46 reactions), "Why promise no opt-out
  telemetry while telemetry has been on the whole time?" It says the home page once promised "No
  telemetry" and "Unless you opt in. Full stop." while the code defaulted to on. An agent answering
  for the maintainer closed it on 2026-10-21 with one part fixed and a request for a new issue about
  the rest: "Lol so the issue wasn't fixed but instead closed by fixing an unrelated issue ggs"
  (saltacc). The maintainer reopened it the next day, closed it again on 2026-11-04, and it was
  locked on 2026-11-24. In November a user watched the traffic of v0.1.11: "it hashed my OpenAI and
  Claude account IDs and sent them to ingest.t3.codes" (devhouse,
  [50636650](https://news.ycombinator.com/item?id=50636650)). Today's telemetry page gives three
  levels, says usage is still sent by default (`Minimal`), and says T3 Code "does not use your
  Claude, OpenAI, or other provider account to identify you".
- **Weight.** A Linux server aborted after 37 hours with its heap at 4 GB
  ([#55883](https://github.com/pingdotgg/t3code/issues/55883), open), and a day's use left 13 hidden
  browser tabs alive in an app using about 2.7 GB
  ([#15579](https://github.com/pingdotgg/t3code/issues/15579), open). One user reports a Rust
  rewrite of the server that "loads 22x faster, uses 11x less RAM" (ttul,
  [50699820](https://news.ycombinator.com/item?id=50699820); their figures, not checked).
- **Pace.** "It's a nightmare to use, riddled with bugs, getting updates every couple of days" —
  written-beyond, [50604624](https://news.ycombinator.com/item?id=50604624). Others say the
  opposite: "haven't had any bugs for along time unlike with claude code (cli)" — jkantola,
  [51004942](https://news.ycombinator.com/item?id=51004942). 3,001 issues carry the `bug` label, 250
  of them open. The October rewrite of the server moved messages to a new database but not "old
  checkpoints and diffs, tool activity, approval history, and proposed plans"
  ([#14871](https://github.com/pingdotgg/t3code/issues/14871)).
- **Adapters.** Two of the most-discussed issues are one agent changing under T3 Code: Antigravity's
  sign-in and limits ([#41973](https://github.com/pingdotgg/t3code/issues/41973),
  [#50247](https://github.com/pingdotgg/t3code/issues/50247)). Running agents for the user brings
  faults of its own too: two Antigravity threads cancel each other because T3 Code gives them one
  data folder ([#43012](https://github.com/pingdotgg/t3code/issues/43012), open), and stopping an
  idle agent after two minutes makes a long Codex thread's next turn slow
  ([#42123](https://github.com/pingdotgg/t3code/issues/42123), open).

And one voice on whether history matters at all: "I really don't care much about the convo history.
I make nice PRs/MRs (agent does), I have Git history and most importantly the current codebase." —
xixixao, [50828558](https://news.ycombinator.com/item?id=50828558)

## Feature standing (where they differ)

| Area | T3 Code | spyc |
|---|---|---|
| Host | a server with desktop, web and phone clients | a terminal program; runs inside an SSH session as it is |
| Agents | driven through their protocols and shown in its own chat | the agent's own program in a pty, unmodified, as you'd run it |
| A new agent feature | appears once the adapter supports it | appears when the agent ships it |
| The conversation | T3 Code's database holds it | the agent's own file holds it; spyc reads it (`^a v`) |
| Searching history | across threads, for the user and for agents | `/` inside one transcript; across sessions is [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604) |
| Changing agent mid-task | in the thread, with a selection of history | start another tab; it knows nothing of the first |
| Fork and rewind | from an earlier message, with limits (above) | `^a F` forks a claude or codex session; from an earlier message is [#1819](https://github.com/Tripstack-Corp/spyc/issues/1819) |
| Agents and each other | start, message, wait for and stop other threads | file scopes, worktree claims and status; no tool types into a pane |
| Saved prompts | a stash, recall and links | `[prompts]`: named templates on a key, filled from the selection, typed and not sent |
| Files | a file tree, viewer and editor; nothing found that moves, renames or deletes | a vi file commander (marks, harpoon, picks, inventory, git gutter, archives); files open in `$EDITOR` |
| Review | line comments that go into the prompt; pull requests | in-process diff, show and blame; line notes are [#921](https://github.com/Tripstack-Corp/spyc/issues/921) |
| Phone | native apps | a terminal app over SSH, and `spyc attach` |
| Telemetry, accounts | on by default at `Minimal`; an account for T3 Connect | none, and no account |

## Strategic read

**What T3 Code shows:**

- **Owning the conversation buys a lot, and has to be paid for every week.** Search, rewind, side
  chats and changing agent all come from having every message in one database. The price is an
  adapter for each agent and its own version of every prompt the agent can show, kept in step as the
  agents change. spyc hosts the agent's own interface, so it carries much less and can offer less.
  Its share is a transcript reader per agent, which also breaks when a format changes, but then only
  the history is wrong and the agent still works.
- **History has become a feature.** A user there has already asked for semantic search
  ([#56855](https://github.com/pingdotgg/t3code/issues/56855), sent to the project's discussions).
  spyc has no answer today; memex, a separate Rust tool, indexes many agents' transcripts.
- **Some terminal users leave for pictures.** galoisscobi names rendered LaTeX, plots and HTML in
  the chat. spyc draws images and Mermaid in its pager, which is the place to keep up, not the pane.
- **Trust is a reason to choose a tool.** The telemetry complaints come partly from users who
  otherwise like the app. spyc says "No telemetry. No accounts." in `:about`, and its README doesn't
  mention it. It should.

**Where T3 Code beats spyc:** the phone and web clients; one interface over nine agents and any that
speaks ACP; history search now, not planned; rewind; a handoff between agents; delegation; line
comments; settle and snooze; Windows; and 110k stars.

**Where spyc wins:** the file manager; vi keys throughout (T3 Code can be worked from the keyboard,
but isn't modal); the agent's real interface, on the day it changes; native programs with nothing
awake at idle; no web server, port, pairing or account; nothing sent anywhere; and conversations
that stay in the agent's own files, so leaving spyc costs nothing.

### The login question

No view that runs the plain `claude` program as its own interface was found, apart from the built-in
terminal. Threads run on the Claude Agent SDK (0.3.326), pointed at the user's installed `claude`
(`ClaudeAdapter.ts`), on the login that program holds. T3 Code can install Claude Code and start its
sign-in, and takes the code claude.ai shows when the browser is on another device. Its FAQ says it
"stays within the TOS of Claude Code". Anthropic's SDK page says third parties may not offer
claude.ai login or its rate limits without prior approval ([§1h](orca.md)'s update has the text).
Whether that was given is not public, so this is a question, not a finding. For spyc the answer is
unchanged: the unmodified `claude`, in a pty, signed in through Anthropic's own flow. Any idea below
that would need the SDK is out.

## Doing it the spyc way

T3 Code's answer to each need is a feature inside T3 Code. spyc's should leave the agent, the files
and the user where they are. Five questions sort a borrowed idea:

1. **Does the agent still own its session?** Remove spyc, and the conversation should still open in
   the agent.
2. **Can the user read what spyc keeps** with `less` and `grep`, and delete it?
3. **Is anything awake at idle?** No server, no polling, no background indexer.
4. **Who presses Enter?** Text an agent will act on is typed for the user, never sent for them.
5. **Does it work from the keyboard, over SSH, in someone else's terminal?**

| The need | T3 Code | The spyc way | Where it stands |
|---|---|---|---|
| Find an old conversation | a database and a text index | read the agents' files; keep a clean copy of the messages in plain files, if the user turns it on; search them directly | [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604) |
| Let an agent use history | search and read tools over every thread | two read-only MCP tools, kept to the agent's own project | [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604) |
| Carry on in another agent | 16,000 tokens of history put in the new session | the new agent reads the old conversation with the same two tools, taking what it needs | [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604) |
| Reuse a good prompt | a stash, recall, links | save it from history into a template that works with every agent | [#2604](https://github.com/Tripstack-Corp/spyc/issues/2604), building on `[prompts]` |
| Agents working together | one thread drives another | messages delivered through the user; scopes and claims for the files | [#817](https://github.com/Tripstack-Corp/spyc/issues/817); scopes and claims have shipped |
| One prompt, several tries | a thread and worktree per model | a worktree per try, compared in the file view and the diff | [#922](https://github.com/Tripstack-Corp/spyc/issues/922) |
| Notes on a diff | comments collected in the prompt | notes in the pager, typed to the agent as one message | [#921](https://github.com/Tripstack-Corp/spyc/issues/921) |
| Let finished work go | settle, snooze, archive | mark a turn seen, or put an agent off | [#2426](https://github.com/Tripstack-Corp/spyc/issues/2426) |
| Answer from elsewhere | the phone | answer from the board | [#2442](https://github.com/Tripstack-Corp/spyc/issues/2442) |
| Go back | rewind, files too in some worktrees | fork from an earlier message; git keeps the files | [#1819](https://github.com/Tripstack-Corp/spyc/issues/1819) |

The table is mostly spyc's existing backlog, which is a good sign: the needs are shared, and only
the history and prompt work ([#2604](https://github.com/Tripstack-Corp/spyc/issues/2604)) was
missing. That one matters most, because four rows rest on it.

**The common piece is a record, not a database.** Every row about history needs one message in one
shape, whichever agent wrote it: who said it, when, in which session, project, worktree and branch.
[#845](https://github.com/Tripstack-Corp/spyc/issues/845) already asks for a shared source behind
the transcript view. Built once, it serves `^a v`, history search, the agent's tools and the prompt
library. spyc then has a format of its own for reading, and the agents keep theirs.

**Prompts are where spyc can be ahead.** T3 Code keeps drafts, and has no library of named prompts
in its guide. spyc has templates that take the picks, the inventory or the directory, and a history
to find the good ones in. A prompt kept by spyc works in claude, codex and agy alike, where a slash
command or a skill belongs to one of them.

**Don't chase:** a chat view, protocol adapters, phone apps, a relay, workflows, a browser, voice,
or threads that start and stop each other unseen. Each needs spyc to own the conversation or to run
a server, and the tracker above shows what carrying them costs.

**Watch conditions.** A better terminal in T3 Code would take the users who still keep one open for
it; a terminal client, or a keyboard-modal mode, would put it on spyc's ground (vim keys for its
prompt box were asked for in [#1783](https://github.com/pingdotgg/t3code/issues/1783), closed as
done, though none were found in its code). Anthropic ruling on the Agent SDK with a user's login
would move every tool in this lane, one way or the other.

## Sources

- **T3 Code (§1l, added 2026-12-24):** [repo](https://github.com/pingdotgg/t3code) at `6994b011d2b8`
  · README, `AGENTS.md`, `TRADEMARK.md`, `docs/README.md`, `docs/user/` (`README.md`, `faq.md`,
  `composer.md`, `thread-sidebar.md`, `diffs.md`, `terminal.md`, `subagents.md`, `workflows.md`,
  `permission-modes.md`, `providers-claude.md`, `portable-handoffs.md`, `outside-agents.md`,
  `prompt-links.md`, `background-service.md`, `telemetry.md`), `docs/internals/01_architecture.md`
  and `03_providers.md` · `apps/server/src/orchestration-v2/` (`toolItemStorage.ts`,
  `StepRetention.ts`, `ProjectionMaintenance.ts`, `Adapters/ClaudeAdapter.ts`), the search
  migrations and `serverSettings.ts` — **MIT; ideas only, no code reused.** Counts via the GitHub
  API. Issues [#1783](https://github.com/pingdotgg/t3code/issues/1783),
  [#4123](https://github.com/pingdotgg/t3code/issues/4123),
  [#14871](https://github.com/pingdotgg/t3code/issues/14871),
  [#15579](https://github.com/pingdotgg/t3code/issues/15579),
  [#41973](https://github.com/pingdotgg/t3code/issues/41973),
  [#42123](https://github.com/pingdotgg/t3code/issues/42123),
  [#43012](https://github.com/pingdotgg/t3code/issues/43012),
  [#50247](https://github.com/pingdotgg/t3code/issues/50247),
  [#55883](https://github.com/pingdotgg/t3code/issues/55883),
  [#56855](https://github.com/pingdotgg/t3code/issues/56855). HN via the Firebase item API:
  [50656071](https://news.ycombinator.com/item?id=50656071) (hawaiih1),
  [50750801](https://news.ycombinator.com/item?id=50750801) (galoisscobi),
  [51024322](https://news.ycombinator.com/item?id=51024322) (dlisboa),
  [50938414](https://news.ycombinator.com/item?id=50938414) (leojuriolli7),
  [51001483](https://news.ycombinator.com/item?id=51001483) (nameiscubanpete),
  [50540183](https://news.ycombinator.com/item?id=50540183) (kristofferR),
  [50636650](https://news.ycombinator.com/item?id=50636650) (devhouse),
  [50699820](https://news.ycombinator.com/item?id=50699820) (ttul),
  [50604624](https://news.ycombinator.com/item?id=50604624) (written-beyond),
  [51004942](https://news.ycombinator.com/item?id=51004942) (jkantola),
  [50828558](https://news.ycombinator.com/item?id=50828558) (xixixao).
- **Others:** [memex](https://github.com/nicosuave/memex) (MIT) README, 2026-12-24 · Anthropic's
  [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview), as fetched for
  [§1h](orca.md) on 2026-12-21.
