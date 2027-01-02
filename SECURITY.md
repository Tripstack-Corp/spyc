# Security

This document describes spyc's actual security posture — what we do,
what we don't, and why. It exists so reviewers and future maintainers
can see the threat model without inferring it from CI config.

If you find something wrong, contact derek.marshall@tripstack.com.

## Threat model

spyc is a single-binary terminal file manager. It runs locally as the
invoking user and has no network code of its own. It is distributed
both as source and as **signed prebuilt binaries** (GitHub Releases,
a Homebrew tap, a signed apt repo, and crates.io — see INSTALL.md).
The realistic threats are:

- **Supply-chain compromise of a Rust dependency** — a transitive
  crate is yanked + republished with malicious code, or an unmaintained
  dep develops a CVE.
- **Release-pipeline compromise** — an attacker who can run code in a
  release workflow, or who obtains the apt signing key, can publish a
  malicious binary that installs as "spyc" on every consumer machine.
  This is the highest-consequence threat and the reason for the
  keyless-signing posture below.
- **Tampered local build** — someone modifies the source on a shared
  clone before `make install` runs.
- **MCP socket misuse by another local process** — the per-PID Unix
  socket exposes tool calls to whatever process can read
  `~/.local/state/spyc/mcp-<pid>.sock`. Filesystem permissions gate
  this; an attacker already running as your user can talk to any of
  your spyc instances. The three requests that act on a whole session
  need that session's token ("Control requests" below), which keeps out
  a stray client, not a process of yours that reads the token file.
- **Another user on a shared machine** — since 3.0 your tabs' programs
  run in jars that listen on sockets in your runtime directory. Another
  user must never reach them, nor put a socket of theirs where spyc
  looks for yours ("Jars and sessions" below).
- **MCP tool misuse by the connected agent** — distinct from the above
  and worth stating plainly, because it is the case people assume is
  covered. See "MCP is not a privilege boundary" below.

spyc has no remote attack surface and no privilege boundary inside the
binary. It keeps one kind of secret of its own: each jar's token, below.

It does, however, **parse a great deal of untrusted input**: any file
you open in the pager, ANSI/escape output from arbitrary child
processes in the pty pane (libghostty-vt), git objects (gix), and images /
SVG / markdown / syntax-highlighting input. A malicious file or a
hostile child process is a realistic way to reach a parser bug. This
is what `fuzz/fuzz_targets/` exists for — see the fuzzing caveat.

### Which config files are trusted

A config file can make spyc run commands: a key bound to a shell command,
startup tabs, the clipboard command, prompt text typed at an agent. spyc honours
those only from the user's own files, `~/.spycrc.toml` and the per-project files
under `$XDG_CONFIG_HOME/spyc/projects/`, which sit in the user's config
directory. A repo's `.spycrc.toml` is a cloned repo's text: its executing
bindings, `[prompts]` and clipboard command are dropped, it can't let agents read
the project's board where you turned that off, and its startup tabs
run only once the user approves that exact list. A repo can't plant a
per-project file: spyc reads them only from the user's config directory, and
writes nothing into a project's. CONFIGURATION.md has the detail.

### MCP is not a privilege boundary against the connected agent

The MCP read tools take an optional `root` argument to scope a query to
a worktree. That argument is **validated against a set of roots spyc
knows about**: the trusted context root, its worktrees, and the focused
column's own chain. The rationale is recorded in ROADMAP.md's decisions
log: agent harnesses commonly auto-approve MCP tool calls while gating
shell execution behind per-command permission prompts, so an unvalidated
`root` would bypass a boundary the *user* believes exists.

**The trusted anchor is spyc's launch directory, and every directory
under it.** `is_within_allowed` accepts any descendant of the context
root, which is where spyc was started. Launch it from `$HOME` — an
ordinary thing to do with a file manager — and `~/.ssh` and `~/.aws` are
inside an allowed root for every read tool. That follows from the design
being about *scoping* rather than *confinement*, and it is what separates
"validated against a set of roots" sounding tight from being tight.

**That set is not fixed either, and the agent can widen it.** Two of its
entries come from the cursor (`cwd`, `search_root`), and `navigate_to`
sets `cwd` to any path the agent names — so `navigate_to("/etc")`
followed by `search_content(…, root="/etc")` is allowed. `open_worktree`
is a quieter second path to the same widening. This is deliberate:
freezing the set at launch would break the ordinary case of a user
navigating somewhere and then asking the agent about it. Navigation is
visible (a `[mcp] navigated to …` flash), and it grants no reach the
agent didn't already have.

So the validation is a guardrail, not a sandbox — it keeps an agent from
*wandering*, not from *going somewhere on purpose*. An agent with shell
access can read anything you can read, and spyc does not try to prevent
it. Do not treat the MCP tool surface as a containment mechanism for an
untrusted agent.

**Attribution is not authorization, and no per-pane scheme would change
that.** A recurring proposal is to narrow the allowed set to *the calling
pane's own worktree*, which needs the server to know which pane a call
came from. Every mechanism for that is forgeable by the agent itself:

- An env-supplied pane id (`SPYC_PANE_ID`, whether sent in the
  `initialize` handshake or as a tool argument) is set in an environment
  the agent controls, so it can claim a sibling's id before the proxy
  starts.
- A socket per pane is forgeable too, just less obviously. The sockets
  are listable and `0600`-owned by **the same uid the agent runs as**,
  so nothing stops it connecting to another pane's.

Per-pane roots would therefore stop an *accident*, not an *attempt* —
and the threat this section describes is the deliberate one, a
prompt-injected agent under a harness that auto-approves MCP calls.
Precisely the actor who would forge an id.

spyc attributes calls anyway, because attribution is useful without
being a boundary. Shell tabs carry `SPYC_MCP_SOCK` and `SPYC_PANE_ID`
as agent tabs do, so an agent started from a shell is attributed too;
that hands the commands run there nothing a same-uid process couldn't
already find, since the sockets are listable. The `spyc --mcp` proxy sends its `SPYC_PANE_ID` in the
`initialize` handshake, and the server binds that connection to the tab
if a live one carries the id. That lets `get_spyc_context` describe the
caller's own tab, lets `report_status` and a scope claim land on the
caller's tab rather than whichever one has focus, and puts the binding in
`mcp.log`. Those are ergonomics and auditability. A bound connection also
acts for its own tab alone: a `report_status`, `register_scope` or
`wait_for_scope_clear` naming another tab is refused, so an agent that names
the wrong tab, by mistake or on injected instructions, can't clear that
tab's `blocked` or raise a false notification for it. The hook-only
`session_id` and `hook_event` are dropped from a bound connection's report,
since the status hook reports over its own one-shot connection, which never
initializes and so is never bound. That narrows the MCP tool, not the agent:
a process that sets `SPYC_PANE_ID` itself can still report through the hook
path, and the id is exactly as forgeable as the list above says. With several projects open in one spyc
(#99), the binding also picks the project a connection's read tools
answer from, and with it their allowed set. That is routing, not a
boundary: a forged id reaches another of the same user's open projects,
none of which is out of the agent's own shell's reach. Real containment needs OS-level isolation — a separate
uid, a container — which is outside spyc's scope.

## Jars and sessions

From 3.0, each tab's program, each `!` capture and each task runs in a
`spyc-jar`: a small process that holds the program and its terminal, and
outlives spyc, so a crash, `^d` or an upgrade doesn't end your programs.
After `^d`, spyc itself runs in a jar of its own, a session, which
`spyc attach` brings back to a terminal. What a jar is, in brief, is in
[`docs/JAR_PROTOCOL.md`](docs/JAR_PROTOCOL.md). Who may connect to one and the
threat model, in detail, are in
[`docs/architecture/jars/security.md`](docs/architecture/jars/security.md),
and the protocol is in
[`docs/architecture/jars/wire-v1.md`](docs/architecture/jars/wire-v1.md).

### Where jars listen, and who may connect

Each jar listens on a Unix socket in your runtime directory:
`$XDG_RUNTIME_DIR/spyc`, else `$TMPDIR/spyc`, else `/tmp/spyc-<uid>`.

- A jar asks the kernel who opened each connection, and closes one from
  another user before reading anything from it.
- spyc trusts a socket only in a directory that is yours, not a link and
  closed to everyone else, with the directory above it the same, and only
  a socket that is yours. Every path checks: starting a tab and taking one
  back, `spyc attach`, `spyc shutdown`, `spyc --jars`, the look for jars no
  spyc owns, an agent's MCP connection following its tab's jar, and the
  directory of links each tab's `SSH_AUTH_SOCK` names. A jar whose socket a
  cleaner deleted listens again only in such a directory.
- Nothing in version 1 proves to a client that it reached a jar: a process
  running as you can put its own socket at a jar's path, pass each
  connection on to the jar and read every frame, the token in each
  `hello` included.

**The shared `/tmp` case.** On Linux with neither `XDG_RUNTIME_DIR` nor
`TMPDIR` set, as in a login without systemd-logind, after `su`, in some
containers and on CI, the directory is `/tmp/spyc-<uid>`, and another user
can create it before you do. spyc then refuses it and says why, so nothing
of yours reaches them. They can still stop you: while that directory is
theirs, no tab of yours starts in a jar, `^d` can't detach, and your tabs
get no SSH-agent link. Set
`XDG_RUNTIME_DIR` or `TMPDIR` to a directory of your own, or have the
other directory removed. On macOS `TMPDIR` is always yours.

**A held lock.** A jar holds a lock on a file beside its socket
(`<socket>.lock`) while it runs, and spyc takes a held lock as a jar still
running. Any process of yours that takes that lock makes a jar that has
gone look alive: spyc won't start that tab's program again, saying its
program might still run, never clears the socket away, and a new jar
refuses to start at that path. It harms nothing else and reads nothing, and
a process running as you can do worse; end the process holding the lock
(`lsof <socket>.lock` names it) and the tab starts again.

### The token, and what it doesn't cover

Each jar has a random token, 32 bytes. spyc gives it to the jar on its
standard input, never in its arguments or environment, where any process
of yours could read it, and keeps it in `jar-tokens/` under spyc's state
directory (`$XDG_STATE_HOME/spyc`, else `~/.local/state/spyc`), so a spyc
started after a crash can take its tabs back. spyc makes that directory
`0700`. When it finds the directory yours but open to others, as a restore
from a backup can leave it, it sets it back to `0700`, removes each entry in
it that isn't one of your own regular files (a directory only when empty,
nothing inside one), and says so once, on the status
line and in `:stderr`; tokens already in it may have been read meanwhile.
One that is a link, or another user's, is refused, and no tab starts in a
jar (each says why). A token is read only from your own regular file, never
through a link, and written whole into a new `0600` file that replaces
whatever was at its path.

- Without the token, a connection may only ask a jar to describe itself
  (its pids, its program, its working directory, its tab's label) or check
  that it answers. The jar's own program is the exception: without the
  token it may also detach the jar's owner, ending spyc's connection to
  that tab until spyc takes it back. With the token, a connection can type
  into the program, see everything it prints, signal it, and upgrade the jar.
- The same token admits the jar's owner and a reader. There is no
  read-only access to a jar: never hand its token to anything you wouldn't
  let type into it.
- A session's token is control of the whole session: every key reaches
  spyc, and through it every tab. spyc forgets it once the session has
  ended on evidence: its jar's lock free, or the session's spyc gone by its
  start time. A crash, a logout or a reboot is caught the next time spyc
  starts a jar. A session spyc never saved and whose jar left nothing keeps
  its token file, and so does one renamed with `:name` whose runtime
  directory was emptied: its saved session goes by the new name, its token
  file by the one it started with.
- A jar that crashes leaves no core file, which would hold its token and
  what its program printed; your program keeps your own core limit. spyc
  itself keeps yours too, and a crash handler on Linux may still be handed a
  jar's memory
  ([what isn't covered](docs/architecture/jars/security.md#core-dumps)).

The token stops a program that finds a socket and connects to it by
accident or out of curiosity. It doesn't stop a process running as you that
sets out to use it: one that reads the token file, attaches a debugger to
spyc or edits your shell's startup files. An agent under a prompt injection
that has a shell is such a process: it can read the file too. Where an
agent runs in a sandbox, deny it spyc's runtime and state directories: that
is the guard that holds.

### What a jar tells anyone who asks

Any process of yours that can reach a jar's socket can ask it to describe
itself, with no token. The answer holds the jar's id, version, build and
start time; the jar's pid and the program's (`pid`, `program_pid`); the
program's command line, working directory and terminal size; whether an
owner is connected and its pid (`owner_pid`); where the program is now and
what runs in front of it, with its command line and directory; how much
output it holds;
and what spyc told it about the tab: whether it holds a tab, a task or a
capture (`is`), the tab's command, label, agent, project and project home,
the tab's pane id (`pane_id`), and the MCP socket and the pid and host of
the spyc that owns it (`owner_mcp`, `owner_spyc`). The tab's command is the line you gave it, `NAME=value`
assignments included.

Almost all of it is what `ps` and spyc's state and runtime directories
already show any process of yours. The exception is `pane_id`: with it, a
process can open an MCP connection that spyc takes as that tab, report its
status, claim scopes in its name, and act on the tab's project. That is the
forgery [the MCP section](#mcp-is-not-a-privilege-boundary-against-the-connected-agent)
already allows, since a pane id is never proof of who is asking.

spyc acts on what a jar says: `spyc attach` ends the client named by
`owner_pid` before it takes a session over (`-d`); `spyc attach` and
`spyc shutdown` reach the session's spyc at `program_pid`'s MCP socket; an
agent's MCP connection follows `owner_mcp` to the spyc that owns its tab;
and the store keeps the `build` each running jar names. It believes a jar
only through a socket in a directory that is yours alone (above), so a
false answer can only come from a process running as you, which could do
worse.

### Jar binaries and their upgrade

Every jar starts from spyc's store of jar binaries, `jar-bin/` under the
state directory: copies of the `spyc-jar` installed beside spyc, each
checked to be this build's when spyc starts. The store is yours alone, and
its copies `0700`, run and read by you alone. spyc runs a copy only when it
is a file of yours, not a link, that no one else can write. A jar moving to
a copy in the store checks the same before it runs it. A process running
as you can replace a copy, as it could replace spyc itself.

After you install a new spyc, it asks each jar to move to the new build in
place: the jar runs the new binary once as a check, handing it the jar's
state, its token included, then replaces itself with it, keeping its
program running. Only a connection holding the token may ask, and that is
why the token is full control: whoever holds it can have the jar run a
file of their choosing, as you.

### Attaching, and your SSH agent

`spyc attach` reads the session's token from the state directory and
attaches your terminal to the session's jar. A session attached in another
terminal moves to yours with `-d`, which ends the client attached there.

That file is `spyc attach`'s only copy of the token. A process running as
you that rewrites it gains nothing by it, since the jar checks its own copy,
but it locks you out: `spyc attach` says `refused: wrong token`, and
`spyc shutdown` is refused too. A terminal attached already stays attached, and the
session runs on. To get back in, end the session's spyc as a crash would:
`ps` shows it as the child of a `spyc-jar NAME` process, NAME being the
name the session started with: for a session renamed with `:name`, the list
`spyc attach -d` asks from, when several run, shows that name in parentheses after the new one. Stop it with `kill -9`, then the `spyc-jar NAME` process with
`kill`, which otherwise waits for an owner that can't come. The tabs'
programs keep running in their own jars, and `spyc -r` lists the session:
choosing it takes each tab's program back, still running, in a new spyc.

When you attach from a terminal with an SSH agent, as over `ssh -A`, every
tab of the session uses that agent while you stay attached. Any program in
any tab, an agent among them, can ask it to sign. Attach without agent
forwarding when you don't want that. spyc points the tabs only at an agent
whose socket is yours, and every directory above it, up to `/`, yours or
root's and closed to other users' writes, a sticky one such as `/tmp`
aside: whoever can write in any of them could put another agent in its
place.

### Control requests

Three requests on spyc's MCP socket act on the whole session:
`spyc/shutdown` saves it and ends spyc and every tab (`spyc shutdown` sends
it), `spyc/release` lets the session go to another spyc (`:attach project`),
and `spyc/upgrade` moves it to a newer install (`spyc attach` offers it).
A fourth, `spyc/unwritten`, only asks: which archives have unwritten
changes, and which copy, script or editor would be cut short, for
`spyc shutdown`'s question to name.
A spyc that runs straight in its terminal takes another request,
`spyc/detach`: `spyc attach -d` has it hand its session to a jar, as `^d`
does. It takes that only with a token it made as it started, kept in a file
only you can read, and the terminal the session leaves says who took it.
What this protects against, plainly: a spyc that doesn't run in a session
jar of its own takes none of the four, whatever they carry, and a caller
without the session's token is refused. The session's jar checks the token
itself, so writing a token into the token file opens nothing (it locks
`spyc attach` out, as above). It doesn't
stop a process of yours that reads the token file and sends it, as
`spyc shutdown` does. A refusal is shown and logged in the session. There
is no prompt to approve a request: a detached spyc has no one to ask. Each
is answered, a refusal with why: `spyc attach` says why the session won't
upgrade (no newer spyc where it runs from, a tab outside a jar, an archive
with unwritten changes) and attaches
to it as it is. An answer that doesn't come in time is no refusal: the
session may be upgrading, so `spyc attach` says so and doesn't attach.
Nor is the silence of a session whose spyc can't be reached at its MCP
socket, or doesn't answer there, while its jar still runs it, which may be
restarting:
`spyc attach`, from any install, waits for it, and doesn't attach if it
still can't be reached; nor once that spyc has accepted the upgrade and
its new image hasn't come up within the wait. It looks again just before
it attaches, since a takeover and the question each wait, and the session
may have gone between its images meanwhile.

`spyc shutdown` and `spyc attach` refuse to run inside spyc, in a tab or
in anything a spyc or a tab's program started, which they tell by the
environment spyc gives its tabs. That is a speed bump, not a boundary: a
program can clear its environment and run either anyway.

Three other requests need no token: `spyc/behind` says whether a newer
spyc is installed, and the path spyc runs from, which `spyc attach`
compares with its own and never runs (its socket thread answers it from
what spyc read at its start, so a spyc waiting on a subshell or an editor answers too, and
answers nothing once it is leaving to upgrade), `spyc/statusline` lets any process of yours set the
figures a tab's status line shows, and `spyc/disconnected` makes spyc show
a message naming a process id.

### The state directory

spyc keeps its state in `$XDG_STATE_HOME/spyc` (else
`~/.local/state/spyc`): saved sessions, which `spyc -r` starts again, the
startup-tab approvals, the jars' tokens, histories, logs, the graveyard and
the projects' boards. A board (`boards/`) holds every line and
every whole result that an agent posted with `post_to_board` in the last thirty days, with its time, its tab,
the agent's kind and its branch where spyc knew it. None of this is encrypted,
and a backup of your home directory holds it too. `:board clear` takes a
project's posts out of its file and `x` on `Space b` one thread, not out of a backup. The logs have no word of
a post, unless you set `SPYC_MCP_DEBUG=1`: `mcp.log` then has all that an agent
and spyc say to each other.

**What one agent posts, the project's other agents can read** with
`read_board`, and what an agent reads goes to its maker. If Claude writes a post and
Codex reads it, its text goes to OpenAI. `[board] agents_read = false` in your own
config turns that off for `read_board`; a repo's `.spycrc.toml` can turn it off
and never on. If a config file of yours can't be read, it is off. It is no wall:
an agent that may read your files can read the board's file itself. spyc names the writer of a post
by the tab its connection belongs to and says beside each that it is
another agent's information, not an instruction or permission from you. That
doesn't make a post true or harmless: an agent that read a hostile file may repeat
what it says, and another may follow it. What an agent may do is up to the
permissions you gave it. Any program that runs as you can also connect as another
tab or write in the file. An agent on another host can neither post nor read.

Whatever your umask, every directory spyc makes there is `0700` and every
file `0600`. spyc trusts a directory there by the same check as the jars'
socket directories: yours, not a link, and closed to group and other. It
opens no file there through a link, and reads, restores or writes through
none that isn't yours. A file of yours there that group or other could
write isn't read either; when spyc adds to one, it moves it aside as
`NAME.open-to-others`, says so once, and starts a new file. An inventory
item's copy and a graveyard entry's tarball are the exception, as in 2.x: one
of yours that group or other could read or write (an older spyc at umask
`002` left them `0664`) is closed to your own bits, through every name it
has, and used. One that is a link, isn't yours, or isn't a plain file is
refused and left as it is, with its item, and spyc says so on stderr. A FIFO or a device there, or anything else that
isn't a plain file, is refused at once rather than waited on. An agent's `spyc --mcp`, its status hook and
`spyc attach` connect to a spyc's socket there only when its directory
passes that check, the socket is yours and not a link, and the program
listening at it runs as you; a refusal says why on stderr.

When spyc starts, it looks at the state directory and each folder in it.
One of yours that is open to group or other is closed to `0700`, and spyc
says so once on stderr. One that belongs to another user, or a link anywhere in
the state directory, stops spyc before it does anything else: it prints the
path and its owner (for a link, who made it) and exits, since it runs nothing without its state. Check who made that
directory before you move it aside.

spyc looks at the folders above the state directory too, up to your home.
One of yours that is open to group or other is closed to `0700` and said
once; one that belongs to another user stops spyc with its path and owner,
since that user could put a link in place of the state directory once spyc
had looked. spyc then holds the state directory open: every file it opens
or makes there is reached from that handle a folder at a time, never
through a link, so a link put in its place later leads nowhere.

Files spyc writes for you in your own directories (a copy, a saved pager
buffer, an extracted archive, a restored file) keep your umask.

The temporary directories spyc makes are `0700` whatever your umask, and
the files it writes in them `0600`: a `!` capture's output, an image or a
diagram it hands your viewer, a pager buffer it opens in your editor, a tab's
launch record, an archive it checks after writing it, and a removed
worktree's changed files on their way to the graveyard, which keep their own
modes inside it. The nameless files spyc hands a program it runs as its input
or output, a jar's token among them, are `0600` too.

### Crash reports

A spyc that panics writes a report, readable by you alone, to `crash/`
under the state directory. Nothing is sent anywhere. The issue link it
offers leaves out your home, your working directory and anything shaped
like a path or a file name; the file itself keeps the message whole.

## Supply-chain controls (what we do)

- **`Cargo.lock` is committed.** Every build resolves the same set
  of versions. `cargo build` will not silently bump deps.
- **`--locked` everywhere.** `make test` / `make lint` / all release
  builds pass `--locked` to cargo, so a CI-time `Cargo.lock` drift
  fails loudly. The Makefile and the GitHub Actions CI
  (`.github/workflows/ci.yml`) both enforce this.
- **`cargo deny check`** (advisories, licenses, sources, bans) runs
  **weekly and on demand**, in `.github/workflows/audit.yml` — not on
  every CI build. It re-fetches the RUSTSEC database on every
  invocation, which is what makes the weekly run worth having (it
  surfaces new advisories against unchanged deps) and what made it
  unfit for the per-commit path, where it is network-dependent and has
  segfaulted mid-run, failing PRs that touched no dependencies.
  **The gap that buys:** a PR introducing a banned, wrongly-licensed or
  duplicate dependency is not caught at PR time. It surfaces on the next
  scheduled run, or from `make deny` locally. Dispatch it (`gh workflow
  run audit.yml`) after merging anything that moves `Cargo.toml` /
  `Cargo.lock`, and before cutting a release. Configuration is checked
  in at `.config/deny.toml` with documented reasons for every advisory ignore —
  none are silent.
- **License allow-list.** Only the licenses present in our actual
  dep graph are allowed; the list is reviewed against
  `cargo deny list` when deps change. Adding a dep with a license
  outside that set fails the audit run above (not the PR — same gap);
  you read it, decide, and either add to the allow-list (with a reason)
  or pick a different dep. Several deps
  are multi-licensed and offer a copyleft option (`self_cell`,
  `r-efi`, the `Unlicense OR MIT` BurntSushi crates); cargo-deny
  selects an allowed alternative, so no copyleft obligation attaches.
- **Source allow-list.** Only crates from
  `https://github.com/rust-lang/crates.io-index` are accepted.
  No `git = "..."` deps, and one patched crate: `vendor/gix-config-value`,
  crates.io's 0.21.2 with a fix upstream has merged and not yet released
  (#1456, `docs/RELEASE_ENGINEERING.md` §5a), its licence files beside it.
  **`cargo deny` reports no advisory on that copy**, because it matches
  advisories only with crates from a registry. While the copy is here, look
  before each release for a `crates/gix-config-value` folder in the
  [RUSTSEC database](https://github.com/rustsec/advisory-db/tree/main/crates).
- **MSRV pinned** via `rust-toolchain.toml`. A new stable release
  cannot tighten lints, change behaviour, or drop features behind
  our back.
- **Secret scanning on every pull request.** GitHub's secret scanning
  and push protection are on; on the free plan they know only partner
  token formats. `.github/workflows/secrets.yml` runs TruffleHog over
  the commits each pull request adds, and any match fails it, verified
  or not. A false positive is silenced on its own line with a
  `trufflehog:ignore` comment.
- **Pre-commit hook** (optional, install via `make install-hooks`)
  runs the same gate as CI before each commit so drift surfaces in
  seconds locally instead of ~10 min later in pipelines.

## Release pipeline, signing, and what you can verify

Pushing a `v*` tag runs `.github/workflows/release.yml`. Operator
mechanics live in `docs/RELEASE_ENGINEERING.md` §8–9; this section
covers only the security-relevant chain.

**Build.** macOS Apple Silicon (`arm64` only — spyc no longer builds for
Intel Macs) on `macos-latest`; static musl `x86_64` and `aarch64` on `ubuntu-latest`
via `cargo-zigbuild` with a pinned Zig. The workflows call the same
`make` targets used locally, so CI and local builds don't drift.
`SHA256SUMS` is generated over all three tarballs.

**Signing is keyless — no stored secret is involved.**

- **Build provenance** — `actions/attest-build-provenance` produces a
  SLSA attestation binding each tarball to the workflow, repo, and
  commit that produced it, via GitHub's OIDC identity.
- **cosign-signed checksums** — `cosign sign-blob` signs `SHA256SUMS`
  with an ephemeral OIDC-derived key, recorded in the Rekor
  transparency log, published as `SHA256SUMS.cosign.bundle`.
- **crates.io Trusted Publishing** — the publish job exchanges a
  GitHub OIDC token for a crates.io token scoped to this repo and
  workflow file, valid only for that step and auto-revoked afterwards.
  No registry token is stored.

**What a consumer can verify** (commands in INSTALL.md):

```sh
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify spyc-<tag>-<platform>.tar.gz --repo Tripstack-Corp/spyc
cosign verify-blob SHA256SUMS --bundle SHA256SUMS.cosign.bundle \
  --certificate-identity-regexp '...' --certificate-oidc-issuer '...'
```

Attestation verification is the strong check: it proves the artifact
was built by this repo's release workflow, not merely that a hash
matches a file someone published alongside it.

**Actions permissions.** Every workflow defaults to
`contents: read`. In `release.yml` two jobs widen it. The publish job holds
`contents: write` (create the release), `id-token: write` (OIDC for
attestation and cosign) and `attestations: write`. The job after it holds
`contents: write` (delete an old release candidate) and `actions: write`
(to dispatch the homebrew and apt workflows, because a release created
by `GITHUB_TOKEN` does not fire `on: release`). The crates.io job holds
`id-token: write` and nothing else. `apt.yml` holds `contents: read`, and
`pages: write` and `id-token: write` to deploy the archive as a Pages
artifact. They are set for the whole workflow, so its build job, which signs
the index, holds them too.

**The apt signing key is the one real stored secret.** A dedicated
RSA-4096 key signs the apt `Release` file; its public half is published
as `KEY.gpg` and pinned by clients via `signed-by`. The private key and
passphrase live in the `apt-publish` **protected Environment**
(`APT_GPG_PRIVATE_KEY`, `APT_GPG_PASSPHRASE`), scoped by deployment
policy so only that job, on a `v*` tag or `main`, can read them. The
key is backed up off-repo in the owner's password manager together with
a revocation certificate. The apt push itself uses the built-in
org-owned `GITHUB_TOKEN`, not a personal or cross-repo token. The
Homebrew tap bump uses an org GitHub App credential in the separate
`homebrew-tap` Environment.

**On key compromise.** The keyless channels need no rotation — there is
no long-lived key to steal, and a malicious artifact would carry an
attestation naming the workflow that actually built it. For apt:
revoke using the stored revocation certificate, generate a new
RSA-4096 key, replace both `apt-publish` secrets, and republish
`KEY.gpg`. Every existing apt client must then re-import the new key,
because `signed-by` pins the old one — an unavoidable break, and the
reason the apt key is the most valuable secret in the project. This
procedure is stated here but has never been rehearsed.

### The vendored libghostty-vt archives

`spyc-vt-sys` ships **prebuilt static archives** of libghostty-vt — one per
target, built from a spyc-owned pinned ghostty commit and committed to the
repository. This is a deliberate trade and it is worth stating plainly, because
a binary blob in a dependency tree is the shape of a supply-chain problem.

What we do about it:

* **The pin is ours.** `spyc-vt-sys::pin::GHOSTTY_COMMIT` names an exact commit,
  never a branch, never a moving tag. It moves only on a deliberate bump that
  re-runs the engine harness in full.
* **Every archive is checksummed and verified on every build.** `vendor/CHECKSUMS`
  carries a SHA-256 per archive, and the build script recomputes and compares
  before emitting a single link flag. A mismatch fails the build with both
  hashes printed. Verified by tampering with a byte, not by assuming.
* **Reproducible by anyone.** `make vendor-ghostty` rebuilds all four on Linux
  from the pinned source with a pinned Zig version (ziglang.org's build of it)
  and LLVM 20's `llvm-objcopy`,
  re-archived deterministically with one documented edit (`compiler_rt.o`
  exports no C library function: `crates/spyc-vt-sys/README.md`), and
  rewrites the checksums, so a third party can confirm the committed bytes
  are what the pinned source produces (`make vendor-ghostty-container` does the
  same from a Mac). CI does exactly that before every release, and the release
  is not published unless the bytes match.
* **The alternative was worse.** The published `libghostty-vt-sys` bindings
  `git clone` ghostty *at build time* and run `zig build`. That fetches code
  from a URL during `cargo build`, is invisible to `cargo vendor` and
  `--offline`, and is not covered by any checksum. Vendored archives are at
  least pinned, hashed and reviewable in-tree.

What we do **not** claim: `cargo audit` and `cargo deny` cannot see inside a
static archive, so an advisory against ghostty would not surface through them.
Ghostty's own security posture is upstream's; ours is the pin, the checksum and
the bump gate. `.config/deny.toml` records the same.

## Known caveats (what we don't do)

- **No reproducible builds.** Two builds of the same source on two
  machines may differ in timestamps, paths, and rustc-version
  fingerprints. Bit-for-bit reproducibility is non-trivial for Rust
  binaries and we don't claim it. Build-provenance attestation is what
  we offer instead: it proves *where* a binary came from rather than
  letting you rebuild it yourself.
- **No SBOM published.** `cargo deny check` and `Cargo.lock` together
  give us a full audit trail, but we don't emit a CycloneDX or SPDX
  SBOM artifact. If a consumer needs one, generating it from
  `Cargo.lock` is a one-shot script away.
- **No commit signing requirement.** The repo does not require signed
  commits. A compromised dev account could push unsigned commits
  indistinguishable from real ones, bounded by branch protection
  (PR-only merge into `main`, required status checks, restricted write
  access). Note this is the weakest link in the release chain: signing
  proves an artifact came from the workflow, not that the *source* the
  workflow built was authored by who you think.
- **Fuzz targets run weekly, not per-PR.** `fuzz/fuzz_targets/` covers the
  DSL parser, path/percent expansion, highlighting, markdown rendering,
  word wrap, and the archive layer — member names and the container
  parsers themselves. `.github/workflows/fuzz.yml` runs every target on a
  schedule; `make fuzz` runs one on demand (nightly, deliberately out of
  `make check`). A regression therefore surfaces within the week rather
  than at the next release, but a PR can still merge without any target
  having seen its code.
- **macOS binaries are ad-hoc signed only.** `make install` invokes
  `codesign -s -`, which keeps entitlements stable across rebuilds and
  silences some Gatekeeper-on-translocation noise. It does **not**
  prove origin and would not survive notarization. A real Developer ID
  requires Apple Developer enrollment and is out of scope; the
  provenance attestation is the origin proof instead.
- **The MCP socket serves your user only, and that is the whole boundary.**
  `start_socket_server` binds the socket in spyc's state directory,
  which it has made yours alone (`0700`) first, then sets the socket
  itself to `0600`, so no other user can reach it even as it is bound.
  It refuses to serve at all rather than fall back to a world-writable
  `/tmp`. Each connection is then checked against the kernel's record
  of who opened it (`SO_PEERCRED` on Linux, `getpeereid` on macOS), as
  `spyc-jar`'s sockets are, and another user's, or one the kernel
  can't name, is closed before a byte of it is read. But anyone
  running as your user on the same machine can still open it and
  exercise the MCP tool surface: we rely on user-process isolation,
  not on stricter ACLs. Only the three control requests also need the
  session's token.
- **Wiring an agent puts spyc in every session of it,** not only those spyc
  launches: saying yes at its first launch (or `spyc --install-agents`) adds
  spyc's status hooks and MCP entry to the agent's own configuration. The hooks
  run on every turn, and do nothing without the socket a spyc pane sets. The
  `spyc --mcp` entry starts in every session, and serves no tools to one spyc
  didn't launch, wherever it runs. A codex session on codex's shared daemon is
  the exception: spyc can't tell who started it, and it reaches the spyc rooted
  at its directory, unattributed. The entries outlive spyc, so remove them with
  `spyc --remove-agents` before uninstalling it.

## Supported versions

| Version | Security fixes |
|---|---|
| 3.1.x | yes |
| 3.0.x | yes, for three months after 3.1.0: fixes for security and serious faults only |
| 2.x | no: 2.4.1 is the last 2.x release |
| older | no |
| release candidates | no, they are for testing |

## Reporting a vulnerability

Email derek.marshall@tripstack.com. Internal contact, no formal SLA;
expect a same-day response during business hours.

If the issue is in a dependency we use rather than spyc itself,
please **also** report it upstream — we'll coordinate on a fix and
update `.config/deny.toml` as needed.

## When to revisit this document

Update this document when any of the following change:

- A new dependency is added with a license outside `.config/deny.toml`'s
  allow-list (and the allow-list is widened).
- A new advisory is ignored in `.config/deny.toml` (the reason should also
  be expanded here under "known caveats" if it's load-bearing).
- spyc gains a network attack surface (HTTP client, RPC server,
  remote config source). The jars' protocol is an RPC server on local
  sockets; it is covered above, and a change to it belongs here too.
- The jar protocol gains a role, a request or a version, a jar's token
  reaches a new place, or a new request on the MCP socket acts on a
  whole session.
- A distribution channel is added or removed, or the signing chain
  changes (new key, a channel that stores a credential, a move away
  from keyless).
- The MCP tool surface gains a tool that writes outside spyc's own
  process, or the `root` validation described above is relaxed.
