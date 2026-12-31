# The jar: who may connect

Part of [the jar's overview](../../JAR_PROTOCOL.md): the roles, the threat
model, sharing with someone else and what is fuzzed. What a user has to know
is in [SECURITY.md](../../../SECURITY.md#jars-and-sessions).

## Who may connect

Three roles, named in the `hello`. Whether more than the owner is built in v1
is decision D; the field is v1 either way.

| Role | May | Lasts |
|---|---|---|
| **Owner** (at most one) | Set the size, store the snapshot and the key/value store, choose the overflow mode and linger policy, answer the program's terminal queries, close the pane. The agent's MCP connection and hooks reach the owner's spyc. | Until its connection drops or it misses the liveness deadline. |
| **Keyboard** (at most one at a time) | Type. | From its first frame until an idle gap. |
| **Reader** (as many as an upgrade carries) | Watch: the snapshot and the events after it, then the live stream. | As long as its connection. |
| **Lookup** (a few at once) | Ask the jar to describe itself, or ping. Needs no token. | One question. At most sixteen connections that have shown no token are open at once, the oldest closed to admit another, and none crosses an upgrade. |

**A version-1 jar has one token for its owner and every reader,** and a reader
holding it may ask for an upgrade, which runs a binary the reader names with
the jar's whole state on its standard input. So no party meant to hold less
than the owner is ever given a version-1 jar's token: not a watcher that can
never type (U6), not a read-only share (U15), not any later role. Such a party
goes through a gateway that holds the token itself, or waits for a jar
upgraded to a version that knows its role.

In Rust terms the owner is ownership: it moves on an upgrade and drops on a
crash. The keyboard is a non-lexical borrow, a `&mut` that ends at its last
use. On spyc's side the roles are typestate (`Jar<Reader>`, `Jar<Writer>`), and
the jar enforces the same rules itself.

The owner's jobs don't move with the keyboard. Every resize sends `SIGWINCH`,
and Claude Code repaints in full on each, so the size stays with the owner.
Exactly one spyc answers queries (R15). A reader that falls behind is sent a
`gap` (R12a) and never slows the program.

## Threat model

**Agents run as the same user as spyc and its jars.** Same-uid checks and a
`0700` directory keep out other users, and nothing else. Without more, any
agent could connect to any jar and type into another agent, including at its
approval prompt. No MCP tool can type into a pane today, so jars would open a
new path.

**The proposed mitigation is a token per jar.** spyc creates a random token
when it spawns the jar and hands it over on the jar's standard input, never in argv
or the environment, which other processes of the same user can read. The jar
refuses the owner and keyboard roles without it. spyc keeps the tokens in
memory and writes them, `0600`, into its state directory (`jar-tokens/`, not
the runtime directory beside the sockets), so a spyc after a crash can reclaim
its jars. Readers need the token too, because another agent's screen can hold
secrets. A project move keeps each jar's token: the spyc it left and the one
it goes to read it from the one `jar-tokens/` directory, as any process of
the same user can. A jar's token is the one its start gave it, for its life.

**What it covers:** an agent that finds a socket and connects to it, whether by
accident, curiosity, or a prompt injection that asks it to.

**What it doesn't cover:** a process of the same user that reads the token
file, attaches a debugger to spyc, or edits the user's shell startup files. A
same-uid process that sets out to do harm can already do all of that, so the
token raises the bar for injection without pretending to be a boundary. Where
an agent runs in a sandbox (Claude Code's, Codex's seatbelt profile), denying
it the runtime directory is the stronger mitigation, and the spyc skill can say
so.

**Nothing in version 1 proves to a client that it reached a jar.** A process
of the same user can bind its own socket at a jar's path, pass each
connection on to the jar and read every frame either way, the token in each
`hello` included.

**Other users are outside the jar's model.** The jar refuses any peer that
isn't its own user (R26), whatever token it holds. Another person reaches a
jar only through a gateway grant ([Sharing](#sharing)).

**What the MCP proxy presents: nothing (decision J).** R30a has a pane's
proxy, which runs inside the agent's own process tree, ask its jar where its
owner is. Anything the proxy holds, the agent can read, so the question
should need nothing that could also type or watch. The lookup role answers
it without a token: it may ask the jar to describe itself and ping, and every
other request is refused. What a jar describes is what any process of the
user can find already: the owner's MCP socket, which lives in the same
directory as every other spyc's, the program's command line, which `ps`
shows, and the labels spyc wrote. The token is never among it.

## Core dumps

A jar's memory holds its program's output and its token, so a jar sets its
own soft core limit to 0 and a crash writes no core file (#1855). Its program
keeps the limit the jar was started with. How is in
[jar.md](../jar.md) (`jar-no-core`).

What it doesn't cover:

- **A crash handler on Linux.** Where `core_pattern` names a program, the
  kernel hands it the core whatever the limit, and tells it the limit.
  `systemd-coredump` stores nothing at a limit of 0; another handler may.
- **A debugger or `gcore`** run as the same user, or as root. The threat model
  above doesn't cover those either.
- **A jar that already runs.** One from an older build keeps its limit until
  it is upgraded.
- **spyc, `spyc attach` and the process that starts a jar over ssh.** Each
  holds a token and keeps the limit it was started with. spyc starts programs
  in many ways (editors, `!` without a jar, Lua's `os.execute`), and each
  would inherit a 0 that spyc could give back in only some of them. A core of
  spyc is also what a crash outside Rust, as in its terminal engine, leaves to
  look into, as only a panic writes a crash report. Someone who wants none
  runs `ulimit -c 0` before spyc, and spyc's programs get that limit too.

## Sharing

Everything that reaches beyond one user on one machine goes through a
**gateway**: a separate process that is an ordinary client of the jars (of
spyc's own jar in shape 2, or of a single pane's jar) and terminates the other
side's authentication. A gateway that crashes or is compromised can do no
more than its grants allow, and it can't take the jars down with it.

**Grants.**

- **Read-only by default.** Watching an agent, or the whole spyc, is the common
  case (U6, U15).
- **Write takes an explicit confirmation that says what it means,** in words
  like: "They can type into this pane: run shell commands as you, and approve
  this agent's tool calls." It is never a default, never inherited, and never
  implied by read access.
- **Every write grant expires** and can be revoked at once. Every grant, and
  every write made under one, is logged.
- **A grant names its scope:** one pane, one project, or the whole spyc.

**Transports.**

- **A terminal user elsewhere: SSH,** as the decision log already records
  ("Remote support, when it comes, rides SSH rather than a custom protocol, so
  SSH authenticates the client"). Someone who connects over SSH as you is you;
  someone given a grant connects as themselves, through the gateway.
- **A browser: WebSocket over TLS,** carrying the jar protocol's own frames
  (decision F). It adds a transport, not a protocol.
- **gRPC was considered and set aside.** Browsers can't speak it without a
  grpc-web proxy; in Rust it means `tonic` on `tokio`, an async runtime the
  house style rules out; and it is a large, fast-moving stack under a protocol
  meant to change rarely.

**The web viewer comes almost free with shape 2.** In shape 2 spyc's whole UI is
the output of its own jar, so a browser is one more attach client rendering a
terminal stream, with no web UI to write. It can use the engine spyc already
uses: [ghostty-web](https://github.com/coder/ghostty-web) compiles Ghostty's VT
parser to WASM (MIT, about 400 KB, a drop-in for xterm.js), and Restty and
Vercel's wterm use libghostty-vt the same way. A read-only view on a phone is
the cheapest first version. Open, and on the browser's side, not the jar's:
inline images (kitty graphics), the clipboard through OSC 52, and latency over
a real network.

## Fuzzing

Agents are already a same-user adversary, through prompt injection, and a
gateway brings untrusted input closer still. Every parser is fuzzed before the
protocol freezes:

- **The frame parser,** on the jar's side and on spyc's.
- **The `hello`** and capability negotiation.
- **The handover blob a new jar binary validates before the jar `exec`s it**
  (R33). The most dangerous parser in the design: a malformed blob that gets
  through takes over a live PTY.
- **The gateway's grant and authentication handling,** once it exists.
- **Sequences across the roles,** as property tests: no sequence lets a reader
  type, takes a lease without the token, splits a key frame, or answers a
  replayed query. The jar's three are in `tests/jar_process.rs`
  (`mod sequences`): random messages from a reader never reach the program;
  no `hello` with another token is welcomed, but a lookup's, and nothing a
  lookup sends stops the token taking the lease; and replays from anywhere,
  to owners old and new and to readers, never write to the program. Whether
  spyc answers what it replays, and whether it splits a key frame, are
  spyc's half, with its jar client.

At the freeze the frame and blob targets ran three minutes each over the
final parsers, 14.1 million and 18.3 million inputs, with no crash, and again
after the review reopened version 1: 16.2 million and 21.1 million. The
gateway's targets wait for the gateway.

The protocol lives in its own crate under `#![forbid(unsafe_code)]`, its fuzz
targets run in CI alongside spyc's existing ones, and spyc being public makes
OSS-Fuzz an option later.
