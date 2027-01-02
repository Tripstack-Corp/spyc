# Architecture: MCP

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): spyc's MCP server and its proxy.

## An agent's MCP follows its pane's jar

<!-- SPYC-TRAP: mcp-follows-jar -->
An agent reaches spyc's tools through its MCP proxy, `spyc --mcp`, which
connects to the socket of the spyc that launched the agent (`SPYC_MCP_SOCK`,
named by that spyc's pid). The agent outlives that spyc: its tab runs in a jar,
and after a crash and `spyc -r`, the handover `^d` makes or an upgrade, another
spyc owns the jar. So every spyc records its MCP socket in each pane jar it
owns, as `owner_mcp` (R30a), and the jar forgets it when that spyc goes. A proxy
whose spyc has gone asks its jar, by `SPYC_JAR_SOCKET`, where its owner is now,
connects there, and replays the `initialize` and `initialized` it began with
(`src/mcp/follow.rs`). A request made while no spyc owns the jar waits for one
within its own wait, then gets an error, and the proxy stays for the next. A
request that the spyc that went may have read is never sent again, to that spyc
or to the one that takes the pane back (`src/mcp/proxy.rs`, #1989): it may have
run it, and a call sent twice runs twice, a second worktree or a second scope
claim. One it can't have read goes on, once: the proxy counts the messages that
it wrote whole (`Upstream::end`), and a spyc runs only a message it has all of.
So a call the agent makes just after its spyc went, before the proxy has word of
that, runs in the next spyc. Written whole and never read, it can't be told from
one that ran, and its outcome is unknown. To count, the proxy shuts the
connection first, so a write that a spyc reading nothing holds up ends with it:
each way by itself, as macOS shuts neither of both once the spyc's side has
ended. A writer that still doesn't end counts as having written all it was given.
Neither the proxy nor the server waits in a read. On macOS a read that waits as
either side shuts the connection down can miss that and wait for good, and a
proxy that missed its spyc's end would leave each call to run out its wait, one
that missed its agent's would outlive it. So the proxy, the server and a remote
tab's door read only what a `poll` found (`spyc_jar::awaited`), which
`the_proxy_waits_for_its_spyc_in_no_read`,
`the_server_waits_for_its_agent_in_no_read`,
`the_proxy_waits_for_its_agent_in_no_read` and
`a_far_connection_waits_in_no_read` hold them to. An agent's input that is no
socket is read plainly: it ends only by closing, which a read hears, and macOS's
`poll` never says a FIFO's end (`a_proxy_ends_with_an_input_that_is_a_fifo`). An agent idles for hours and
spyc wakes for nothing, so that poll has no end on Linux. On macOS, where only
reads were seen to miss an end, it begins again once a minute
(`a_connection_that_idles_is_looked_at_once`).
Guarded by `no_order_of_calls_and_ends_runs_a_call_twice_or_tells_the_agent_wrong`,
`a_call_taken_up_just_after_its_spyc_went_reaches_the_next_one_once`,
`a_call_its_spyc_had_part_of_reaches_the_next_one_once`,
`a_call_written_whole_and_never_read_is_told_its_outcome_is_unknown` and
`a_call_sent_on_whose_next_spyc_goes_too_reaches_no_third`. The agent hears at once, before the proxy
looks for the next spyc, that the call's outcome is unknown and to check before
trying it again (#2063), as it does for a call whose wait runs out; only
`initialize` goes again, as the follow replays it to every spyc anyway. Never
"try again" for a call that may have run. One lost
request is known not to have run (#2107): the spyc a pane left by `:detach
project` or `:detach tab`, or that let its jar go for `^d`, `:upgrade` or
another spyc's `:attach` (#2155), answers that pane's next request "not run"
(`src/mcp/moved.rs`) before it closes, never a request it ran and never a
notification, and the proxy sends exactly that request on, once, to the spyc
it follows to, so the agent reads that spyc's answer and no error. It answers
so from the moment the move starts, while the moved session's jar starts and
before it lets the pane's jar go, so no call reaches it as the pane's own
then; when that jar doesn't start, it answers the pane again (#2037). A
`wait_for_scope_clear` still waiting as that connection closes is answered "not
run" too: it has changed nothing, so the proxy sends it on with the other. A
spyc that ends with a wait open and no further request read closes the
connection, and that wait's outcome is unknown, as for any call. The jar can
still name the spyc the pane left as the proxy follows, while that spyc lets
the jar go, so that spyc answers an `initialize` naming the pane "not run"
too, rather than binding it by its cwd, and the proxy asks the jar again until
a spyc takes the replay, within the request's wait; when the wait runs out,
the agent reads "not run", and the request has run nowhere. With no answered
`initialize` to replay, as for a proxy that starts while its pane moves, the
agent's own `initialize` is what the follow sends to bind, so a spyc that
refuses it is passed by the same way, each try after a new look at the jar.
An `initialize` whose wait ran out is replayed as an answered one is, since
its spyc may answer it late and bind the session (#2235). So is one given up
as no spyc took the pane, or as the agent cancelled it (#2259): a call sent
after it on a connection nothing had bound would run in that spyc's launch
project, for no pane.
The agent's cancel is read as it comes, while the proxy follows, so a request
the agent cancels then, a held one, one that waits for a spyc to take the
pane (#2132) or one sent after that one (#2144), is never sent on, nor
answered. Once the agent's input has ended, the proxy writes what the agent
sent last before it closes its connection, for 5 s at most with a spyc that
doesn't read (#2180). A request the spyc it went on to answers "not run" too
goes no further: that answer is the
agent's. Any other error is the agent's answer as it came. The answer's code,
`-31001`, is outside the range JSON-RPC reserves (`-32768` to `-32000`),
which no JSON-RPC or MCP specification assigns: MCP takes codes from that
range for itself (`-32002` was its "resource not found") and leaves
`-32000` to `-32019` to each server with its own meaning, so another
server's error could carry any of them. The proxy holds a request only on
that code with `"spyc/notRun": true` in the error's `data`, so another
server's error with the same number is the agent's answer at once. The
status hooks and the statusline forward (`spyc --statusline`) ask the jar
first too, and send nothing when it names no spyc in reach and isn't known to be the
pane's, by the rule below. A proxy that ended with its first spyc left
the agent without spyc's tools for the rest of its session, and nothing said
so: the agent's own tool calls just failed.

**A pane's proxy starts on the spyc that has the pane, or on none**
(`src/mcp/pane_spyc.rs`, #2066). A call that changes something isn't to run in a
project the agent's pane doesn't belong to, and three programs of a spyc run in
another's pane, listed below, are all that still do so. The agent's directory
doesn't say which project that is: a spyc open in a folder above holds the directory and not
the pane, and `create_worktree` there would branch the wrong repository. So a
new proxy whose environment names a pane asks the pane's jar for its owner
first, and takes that spyc when it launched the agent or says it holds the
pane, by `get_spyc_context` on a connection that names it. With no owner named,
or one that hasn't the pane, the spyc that launched the agent is asked the
same: its pid may be another spyc's by then. So is it when the jar runs and
doesn't answer in time, as on a machine under load: whose it is isn't known then.
With no jar to ask, the pane's own gone or a tab that a spyc before 3.1 runs outside one, the
launching spyc's socket is taken when it answers. After that come the spycs rooted at the
agent's directory or above, each only when it says it holds the pane, as a
restored tab's does. A jar that says it holds another tab, or a capture, isn't
the pane's (`pane::jar::whose`), nor is one not told its tab yet, its spyc having
ended just after the start, or one that doesn't answer or has gone, when its socket
isn't named by that pane's id (`far_name::named_for`; a tab's jar on another host has the
id's first digits in a name of its own): then a spyc that holds the pane, the
launching one or one found by its root, is taken only when it runs in that jar.
While none has it,
the proxy answers in place, reading only, refuses what would change something,
and looks again at each request, so once `spyc -r` has the tab the next call
reaches it.

The owner is asked because the jar named may not be the pane's. A spyc run in
another spyc's pane sees that pane's `SPYC_JAR_SOCKET`, and a 3.0.0 spyc
passed it on to its tabs with no jar, whose agents would act in the outer
spyc's project by it. So a tab with no jar is given nothing of the outer
pane, but for one spyc gives no id (a script's) or a capture, which keeps that
one name, as `spyc attach` and `spyc shutdown` refuse by it
(`pty_host::native::inherited`). A tab 3.0.0 started keeps what it was given.
The other way about, a script's tab or a capture with a jar of its own sees the
outer pane's id and spyc beside it. In both the launching spyc named holds the
pane named and the jar's owner doesn't; the jar is the stranger only when the
launching spyc runs in it, which is what decides (`pane_spyc::has_pane`).

Once the outer spyc has left, by `^d` say, no launching spyc is there to
decide by, and its session's spyc holds the pane. A script's tab still names
the spyc that started it, by its context file, and its agent goes on in that
spyc's project. A capture's names nothing of its own spyc but the jar, and
codex's entry in a script's tab passes nothing else of it. So a new proxy
refuses the calls that would change something, a call refused being better than
one run in the wrong repository, to four agents of a spyc run in another's
pane, though their own spyc may be there and answer:

- one in a capture, or codex in a script's tab, once the outer spyc has left,
  ended or stopped, and also when `spyc -r` has the outer pane back;
- one in a script's tab, once the outer spyc has left or ended and the tab has
  no spyc or another than the one that started it: that one left by `^d` too,
  or the tab was moved by `:detach tab`;
- one a 3.0.0 spyc without jars started, when a spyc outside the outer pane has
  taken its tab back: to a proxy it looks as a capture does;
- one in a script's tab or a capture whose own jar doesn't say whose it is: while
  it is slow to answer, and for good once it has gone, as when the script ended
  and left the agent running (`nohup`).

Three programs of a spyc run in another's pane still act in the outer spyc's
project. They are told only what the outer pane is:

- a script's tab or a capture that a 3.0.0 spyc started with no jar;
- an agent of a 3.0.0 spyc without jars that was started through tmux, so that
  it doesn't run in the jar it passed on;
- codex in a script's tab or a capture, started while its entry, a 3.0.0
  spyc's, passed its proxy the outer pane's id and spyc and not the jar (#2611).

## MCP server

`src/mcp/` runs a JSON-RPC server on a PID-scoped Unix domain
socket so multiple spyc instances coexist. Two transports share
the same dispatch:

- **`spyc --mcp`** (stdio) — what Claude Code spawns. Proxies to
  the live spyc instance via the socket. An agent spyc launched gets
  read-only tools in place while no spyc has its pane; any other agent gets a
  server with no tools (`mcp::route`).
- **In-process socket listener** — the running spyc accepts
  connections from the stdio proxy.

The agents' MCP `spyc` entry lives in each agent's own user configuration
(see "Agent wiring in user scope" below) and names **no instance**, just
`spyc --mcp`. An agent pane's env carries its spyc's `SPYC_MCP_SOCK` and its
own `SPYC_PANE_ID`, and the proxy connects to that socket, so an agent always
reaches the spyc that launched it, and every spyc on the machine keeps its own
agents (see "The agents' MCP entry names no instance" below). A shell pane
carries both too, so an agent typed into the shell inherits them. An agent
started outside spyc has no pane env and gets a server with no tools and no
instructions: the entry starts in every session of that agent, and a spyc
rooted at `$HOME` would otherwise answer every one. Project-scoped discovery
serves only an agent whose spyc restarted under it, which takes just a spyc
that holds its pane, and a session codex's shared daemon started, whose
directory is what counts. A report reaching a shell tab that isn't running an
agent is recorded but moves no dot.

Enterprise policies are honoured: a `managed-mcp.json` has exclusive control
of claude's MCP servers, and `managed-settings.json`'s
`deniedMcpServers`/`allowedMcpServers` can forbid spyc's entry.

**Two execution lanes** keep the event loop responsive. *Read* tools
(`get_spyc_context`, `search_*`, `list_worktrees`, `git_status`/`git_log`,
`claim_worktree`/`release_worktree`) run **on the socket thread** off a snapshot
of the context file + the pure `git::`/`fs::` facades — no `App` access, so the
loop never stalls. *Light writable* tools (`navigate_to`, `pick_files`, …) send
an `McpCommand` and run on the **main thread**, replying synchronously. *Heavy
writable* worktree mutations (`create`/`remove`/`clean_worktree`) take a third
path (`src/app/worktree_ops.rs`): validate on the loop, run the gix/graveyard IO
on a **detached worker**, then a tiny main-thread reconcile refreshes the
listing + writes the context before replying — so a multi-worktree archive can't
block render/input. Worktree removal is **safe-by-default** (untracked +
uncommitted content goes to the graveyard; a branch is deleted only if merged),
and a worktree can be **leased** (`claim_worktree` writes git's native lock) so a
second agent's cleanup refuses it.

**A call that waits doesn't stop its connection being read (#817).**
`wait_for_scope_clear` parks in the loop for minutes, so a thread of its own
waits for its answer (`src/mcp/parked.rs`) while the connection's thread reads
on. Every other call is still answered in turn on the connection's thread, so
an answer may come before that of a wait sent earlier, and a client matches
answers by id. At most 8 calls wait on one connection, as each has a thread. The
ninth is refused, with why. A cancelled call gives its place back at once, but
its thread stays until the loop hears, so a wait is refused too while 16 such
threads are left on the connection. A cancel (`notifications/cancelled`) ends the wait
it names and no answer is written, as MCP asks, and the connection's end ends
all of its waits. The loop is told of each (`McpCommand::WaitEnded`) and drops
it from its list. Each message is written whole under the connection's one
lock, and the answer to a wait takes the wait off the connection's list under
the same lock. So a cancel that is read before that wins, and nothing is
written. One read later does nothing, and the agent gets the whole answer. A
door for a tab on another host (`src/mcp/far.rs`) still serves each of its
connections one call at a time.

**A connection is attributed to the pane that opened it, and to that pane's
project (#99).** An agent pane's env carries `SPYC_PANE_ID`; its `spyc --mcp`
proxy reads it once and adds it to the `initialize` it forwards, under
`params._meta["spyc/paneId"]`, beside its cwd under `spyc/cwd`. The connection
thread asks the loop to bind it (`McpCommand::Bind`): to the live tab carrying
that id, in whichever project holds it; else to the open project whose root
holds the cwd; else to the active project. It binds once, for the connection's
lifetime, and never from a tool argument, since a per-call id is one an agent
can forget to send.

A bound connection's reads answer from its project's context file, so
`search_root`, the set a `root` argument is checked against, and every read tool
follow the agent's project rather than the one the user is looking at. Its
driving tools (`navigate_to`, `pick_files`, `set_filter`, `open_worktree`, the
worktree jobs) act on that project too: the loop serves each request inside
`App::in_project` (`app/mcp_routing.rs`), which points every handle at the
caller's project and leaves the user's process cwd, frecency, harpoon menu and
flash alone. Work an off-thread worker does for a project lands there the same
way: the worker's result is tagged at the spawn with the project that asked,
and the drain applies one for another open project through `App::land_in`,
which runs it in that project and shows the user any flash it raises, named
for that project (the user started the work, so its end is news). A result
that would act on the view in front of the user instead (a pipe into the
active pane, an image for the full-screen overlay, a Lua script's requests) is
dropped, and the flash says so. A git view still being built is held on its
project's `ProjectRuntime` instead, and mounts in that project's pager when it
is next in view; a project's pager streams are held there too, so a `:grep` or
transcript left running fills its pager on the user's return. What spyc does
for its tabs in the background (draining output, marking exits, resizing,
sending a restored tab's `/resume`, settling agent status and notifying,
pinning codex sessions, shutting down at quit) it does for every project's
tabs (`Runtime::every_tab_set`), and a resize lays out every project's
overlay and width-baked pagers too. Only the project in view asks for a
redraw, and only its active tab can be the focused one. Neither the watcher
nor the git poll looks at a project out of view, so a switch
(`App::switch_project`) re-reads (on a worker) and re-walks every column of
the arriving project and reloads its preview, and writes the departing
project's context file if it is behind; `Space n` opens a project
(`App::open_project`), whose column the switch to it reads, `Space x` closes
one (`App::close_project`: the user is moved out first, then `drop_project`
shuts its tabs down off the loop thread, drops their scope claims and answers
their parked waits, and removes its context file and its root from the
sidecar, keeping it first as a save writes it in
`AppState::closed_projects`, which the manifest saves), `Space j` lists them
in a numbered picker (`App::open_project_switcher`) with the projects closed
lately under them, read on a worker from this spyc's closed projects and the
saved sessions of spycs that have quit (`recently_closed`), and reopens one
as `-r` opens a project out of view (`App::reopen_project`), and the leader's
other project keys move between them. A project's home is its own, and so
is its start dir, the root an agent's cwd binds by: no two open projects
share either (`AppState::home_taken`, `move_start_dir`). Once a project
closes, the archive work it started still lands on the process's mount table
(a write's re-read included), named for it, and enters nowhere; an agent whose
tab closed with it is told so rather than reading from the process cwd, and a
connection bound to no tab binds again, as does one not bound yet, on a call
that reads a context file, once the launch project, whose file the server
starts with, has closed. A config reload (`^R`, or an edit an
open project's rc fires) reloads every open project from its own rc, the one
in view last, and the watcher watches every project's rc; a `spyc.map` key
binds in every project's keymap. `get_spyc_context` adds `project` (its id,
label, home, and whether
the user is in it) and `pane`, that tab's live cwd, worktree root and branch,
beside the fields that describe the user's view. `post_to_board` and `read_board` act for that
tab alone and have no argument to name one. `report_status`,
`register_scope` and `wait_for_scope_clear` act for it alone too, never the
focused one: naming another tab, by `pane_id` or `pane`, is refused before the
call reaches the loop (`protocol::call_target`), and a bound report's hook-only
`session_id` and `hook_event` are dropped, since the status hook reports over a
one-shot that never initializes (#916). A connection bound to no tab keeps the
target it names, and a report naming a pane finds it in whichever project holds
it.
An `initialize` naming neither a pane nor a cwd (an older proxy) and a
connection that never initializes (the status hook) are served exactly as
before. A proxy or status hook that codex's shared
daemon spawned (`codex app-server … --managed-daemon` among its ancestors,
`proc_group::has_ancestor`) inherited its `SPYC_PANE_ID` from whichever codex
started that daemon, so it names that tab, not its own session's: the reporter
stays silent, and the proxy connects unattributed. The proxy's inherited
`SPYC_MCP_SOCK` and `SPYC_CONTEXT` belong to that tab's spyc too, which may be
another instance, so it ignores them and discovers its spyc from its cwd, the
session's directory, where the daemon starts it. It is attribution, not authorization —
SECURITY.md says why.

**A restored tab keeps its pane id.** An agent can outlive the spyc that
launched it: Claude Code can host a session in its own background process, so
after `spyc -r` the tab shows the same conversation while the agent, its MCP
proxy and its hooks keep the env they started with. The session records each
tab's id (`SavedTab::pane_id`) and restore gives it back, unless a live tab
already holds it, so that env still names the tab. Its `SPYC_MCP_SOCK` is dead
by then. A new proxy finds the restored spyc by project-scoped discovery, as
the one that holds the pane, and the status-hook reporter discovers it too, but
only with a pane id to report for: without one, discovery would deliver the
report to whichever tab is focused.

<!-- SPYC-TRAP: mcp-socket-gone-on-evidence -->
**A refused connect never removes a spyc's MCP socket** (#2052). Discovery,
for the proxy and the status-hook reporter, connects to each candidate
`mcp-<pid>.sock`, and a refusal proves nothing: macOS refuses a connect past
a full listen queue, so a busy spyc refuses while it runs. A socket is removed
only when the pid in its name names no process (`sysinfo::pid_alive`): every
spyc binds the socket named by its own pid, so with no process of that pid its
spyc has gone. A reused pid reads alive and keeps a gone spyc's socket, which
is safe: discovery skips a socket that refuses, and the sweep at the next start
takes it once that pid ends. A directory whose every recorded spyc has gone is
passed over, and discovery looks at the spycs rooted above it (#2066), where a
pane's proxy still takes only one that holds its pane. One with
a live pid ends the search there, refused or not: an agent whose own spyc is
busy never lands in its parent directory's. A live spyc's socket removed is lost for good:
every agent, hook and `spyc attach` loses that spyc until it binds again.

## The proxy outwaits every reply

<!-- SPYC-TRAP: proxy-outwaits-server-replies -->
When the stdio proxy gives up waiting for an answer, it tells the agent the
call's outcome is unknown, and drops the reply should it come later. A call
the server would still have answered then reads to the agent as a failure,
which it has to check before trying again. So each call's budget on the
server and the proxy's wait for it come from one place, `src/mcp/deadline.rs`.
The server answers within `reply_budget`, either with its result or with its
own timed-out error:

- 5 s for a loop command;
- 15 s for the read tools that walk the filesystem or git, and for
  `get_file_content`, finding the root to read included, since that opens
  repositories (`read_at_root`). A read that takes longer keeps its thread, as
  on a disk that doesn't answer, so with four of one tool's at one root its next
  call there is refused at once (`late_reads.rs`);
- 60 s for a worktree mutation;
- the requested wait plus 2 s for `wait_for_scope_clear`. A wait written as a
  float (`1000.0`) is held to the default, 5 min: a 3.0.0 proxy reads no float
  there and waits the default out.

The proxy waits that budget plus a margin, and never less than
`PROXY_IO_TIMEOUT` (20 s). A proxy runs as long as its agent, so after an
upgrade or a handover it waits on a later spyc: the server publishes its
budgets in its answer to `initialize`, and the proxy waits on those of the
spyc it is connected to, its own table filling only what they leave out.
"What a running proxy relies on from a later spyc" below has the rule.

While the proxy waited a flat 20 s, nothing reported the gap. A real scope
wait, or a slow worktree removal, simply cut the agent off, which defeated the
one tool meant for queueing merges. A budget set anywhere but `reply_budget`
brings the gap back. `the_proxy_outwaits_every_tools_reply_budget` checks
every tool in the list.

## What a running proxy relies on from a later spyc

An agent's MCP proxy, `spyc --mcp`, runs as long as its agent, through every
upgrade and handover, so a later spyc serves a proxy an earlier spyc started.
Each item below is what a 3.0.0 proxy does, and so what every later spyc keeps
for as long as a 3.0.0 proxy may run (#1440):

- **The lookup at the jar.** A proxy whose spyc has gone asks the jar that
  `SPYC_JAR_SOCKET` names where its owner is, by a lookup, and connects to the
  Unix socket the jar's `describe` names as `owner_mcp` (R30a;
  `tests/jar_process/describe.rs` pins the key and its value). A later spyc
  records its MCP socket in each pane jar it owns, and serves a proxy there
  with Content-Length framing.
- **The `initialize` replay.** On that connection the proxy replays the
  `initialize` it began with and `notifications/initialized`, with the
  pane's id under `params._meta` as `spyc/paneId` and its directory as
  `spyc/cwd`. `initialize` asks for the protocol version the first answer to
  it negotiated, whatever the agent first asked for: 2024-11-05, for a 3.0.0
  proxy. A spyc asked for 2024-11-05 answers 2024-11-05 and binds the
  connection to the pane the id names; it may negotiate newer versions with
  clients that ask for them. The proxy keeps the answer from the agent.
- **The budgets.** The answer to `initialize` carries the spyc's reply budgets
  in its `_meta`, MCP's place for an extension, under
  `io.github.tripstack-corp.spyc/replyBudgetsMs`: an object from a tool's
  name to the most milliseconds the spyc takes to answer a `tools/call` of
  it, with its result or an error, and `default` for a tool the proxy doesn't
  know and for any request but a `tools/call`. The proxy waits a request's
  entry plus 5 s, and never less than 20 s.
  It falls back to its own table for a tool whose entry it can't use (anything
  but a whole number above zero) and for a tool it knows that the object
  doesn't name; a tool it doesn't know gets `default`, or, when that is
  missing or unusable, 5 s. Any other request gets `default`, or, when that
  is missing or unusable, 20 s. A tool whose budget depends on its arguments
  (`wait_for_scope_clear`) has no entry, and the proxy reckons it from the
  call; a later spyc that changes such a budget gives the tool an entry at its
  longest. A proxy that waits out the budget of a request the agent hasn't
  cancelled answers the agent with an error saying its outcome is unknown,
  sends it nowhere again, and goes on to the requests after it: a wait that
  runs out never says the spyc has gone, as a spyc stopped by `^z` or
  starved comes back (#2076).
- **Staying in step.** The proxy passes each message on as it comes, both
  ways, while a call waits too. What the agent sends goes to the spyc: a
  request, a notification such as a cancel (`notifications/cancelled`), or
  its answer to a request of the spyc's, a message with an `id` and no
  `method`, which waits for no reply: the spyc answers it nothing, as
  JSON-RPC answers only requests (#2128). What the spyc sends goes to the
  agent: a message with a `method`, a notification or a request of its own,
  as it is, and each reply. A reply answers the agent's request with its id,
  or, with no id or a null one, the oldest request still waiting whose id is
  null or that wasn't JSON, never one with an id: a spyc from before #2128
  answers the agent's null-id response with a null-id error, which so
  answers no call with an id. A reply to no waiting request is dropped. A
  request with a null id, or a line that isn't JSON, gets exactly one
  reply, with a null id: when its wait has run out, the
  proxy drops the next null-id reply in its place, so a late one never
  answers a later request. A request's wait starts once the requests
  before it are answered, as a 3.0 spyc answers them in turn, and nothing else
  that passes lengthens it. A request the agent cancels gets no answer from
  the proxy, and its reply is dropped, but it stays before the requests after
  it until that reply comes or its own wait runs out, whichever is first: a
  spyc that reads nothing while a call runs (every 3.0 is one) reaches the cancel
  and the next request only when the cancelled call ends. A later spyc reads on
  while a `wait_for_scope_clear` waits (#817), so it answers the requests after
  it first: every proxy from 3.0.0 on finds the request a reply answers by its
  id, wherever it stands among those that wait. So the spyc
  need not answer a cancelled request, and a request waits at most its own
  wait plus, for each request before it, what was left of a cancelled one's
  wait or the time the spyc took over any other. After an Esc during a
  `wait_for_scope_clear`, the next request may wait about 600 s: a 3.0 spyc
  doesn't read its socket during a call, so it sees that request only when
  the cancelled call ends. That follows from the 3.0 server, not from a
  choice of the proxy. A follow starts each waiting request's wait again, so
  that bound runs from the follow. The proxy writes to the
  spyc on a thread of its own, so a write that waits on a spyc busy with a
  call holds up nothing else, and it takes the spyc for gone only when the
  spyc's side of the connection ends or breaks. So a later spyc may ask the
  agent something in the middle of a call, and wait for the answer before it
  replies; that wait counts within the budget it publishes for the call,
  since the proxy lengthens no wait for it.

The tests that pin these are `initialize_asked_for_2024_11_05_answers_it_with_the_reply_budgets`,
`a_follow_asks_for_the_version_the_session_negotiated`,
`after_a_follow_a_call_outlasting_the_old_budget_is_answered_within_the_new_one`,
`a_later_spycs_unasked_messages_reach_the_agent_and_each_request_its_own_reply`,
`an_agents_cancel_reaches_the_spyc_mid_call`,
`a_spycs_request_mid_call_reaches_the_agent_and_its_answer_the_spyc`,
`traffic_during_a_call_doesnt_extend_its_wait`,
`a_backlog_of_the_spycs_messages_doesnt_extend_a_wait`,
`a_backlog_doesnt_lengthen_a_cancelled_requests_hold`,
`a_call_after_a_cancelled_one_is_answered_once_this_builds_server_reaches_it`,
`a_cancelled_calls_wait_running_out_starts_the_next_ones_and_ends_nothing`,
`a_cancelled_calls_reply_after_the_next_answer_is_dropped`,
`a_large_request_mid_call_waits_on_the_server_and_every_request_is_answered` and those in
`src/mcp/deadline.rs`.

## What a pane's program keeps from the spyc that started it

A pane's program, and whatever it starts, keeps the environment it started
with through every upgrade, handover and project move, so a later spyc serves
programs an earlier spyc started (#1449). spyc puts three names in that
environment, and each keeps its name and its meaning for as long as a program
a 3.0.0 spyc started may run:

- **`SSH_AUTH_SOCK`** (`src/pane/launch.rs`): the tab's own link,
  `<runtime>/spyc/ssh-agents/<pane id>` (`pane::ssh_agent`), or, where that
  path is too long for a socket's (104 bytes on macOS, 108 on Linux, the
  NUL among them), `<runtime>/spyc/ssh-agents/<16 hex digits>`, named as
  the tab's jar's socket is. A later spyc keeps each tab's link at that
  path and points it at the agent of the terminal it has now; a link that
  moved would leave a running program's `git push` with no agent. A link
  too long for a socket's path never reached an agent, so its shorter name
  moves no working link. The link goes when its tab closes, and once a
  spyc's start settles when its tab's jar is gone and the link is older
  than a jar takes to start. A link is made anew each time a tab is given
  it, so a restarted or restored tab's is as young as its start. A running
  tab's is made again once its start lands, at every attach and every twelve
  hours (`app::ssh_links`), since macOS's cleaner of `$TMPDIR`, where the links
  are, takes what nothing has used for three days.
- **`SPYC_PANE_ID`** (`src/app/pane_tabs.rs`): the tab's id, which a
  restore, a handover, an upgrade and a project's move keep. A later spyc
  binds a connection whose `initialize` names it to that tab, and counts a
  status report naming it as that tab's.
- **`SPYC_MCP_SOCK`** (`src/app/pane_tabs.rs`): the MCP socket of the spyc
  that started the tab, `mcp-<pid>.sock` in spyc's state directory. It goes
  with that spyc; a proxy holding it then follows the tab's jar (SPYC-TRAP
  `mcp-follows-jar`), as "What a running proxy relies on from a later spyc"
  says.

The jar sets a fourth, `SPYC_JAR_SOCKET`; `docs/architecture/jars/wire-v1.md`
holds it.
