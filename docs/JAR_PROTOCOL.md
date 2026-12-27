# The jar

A `spyc-jar` is a small process that holds one program and its terminal, so the
program outlives the spyc that started it. Each tab's program runs in one, and
so does each background task and each `!` capture. This page says what a jar
does, what it promises and where the details are. Only spyc uses jars: their
protocol is private to it.

## Why spyc has jars

A terminal program ends when whatever holds its terminal goes away. When spyc
held every tab's terminal itself, an upgrade, a crash or a closed window ended
every agent, in the middle of its work.

With a jar between them, spyc can go and come back. The program keeps its
process, its terminal and its output, and the next spyc takes it over, still
running.

**Your programs are in jars from the start.** You don't need to detach first to
keep them through a crash. Detaching (`^d`) puts spyc itself in a jar too, so
that spyc also stays when your terminal goes.

```text
 from the start                     after ^d

 your terminal                      your terminal
      |                                  |
     spyc                           spyc attach
      |                                  |
 ---- close the window, and everything below this line runs on ----
      |                                  |
      +-- jar -- claude              session's jar -- spyc
      +-- jar -- zsh                                   |
      +-- jar -- cargo test                            +-- jar -- claude
                                                       +-- jar -- zsh
                                                       +-- jar -- cargo test
```

| What happens | From the start | After `^d` |
|---|---|---|
| The window closes or an ssh link drops | Your programs run on. `spyc -r` takes them back. | spyc and your programs run on. `spyc attach` takes you back. |
| spyc crashes | Your programs run on. `spyc -r` takes them back. | The same: `spyc -r`. |
| You quit with `:q` | Your programs end. | The same. |
| The machine restarts | Your programs end. `spyc -r` opens your tabs again, and agents go on with their conversations where spyc knows which they were. | The same. |

While no spyc runs, an agent works on without spyc's tools and nothing notifies
you. After a crash you can lose the last two seconds or so of changes to spyc's
own layout, such as a tab's place or a split's size.

**Why the session's jar comes only with `^d`.** A program's work can't be made
again, so it needs a jar from its first moment. spyc can be rebuilt from what it
saves, and a jar of its own would put one more step between your keys and the
screen for people who never detach. So the first `^d` starts the session's jar
with a new spyc in it. That spyc takes over your tabs while their programs run,
and the old one ends. The jar then stays for as long as the session does:
`spyc attach` only connects your terminal to it.

A jar holds its program by a terminal of its own. Everything else reaches the
jar through a Unix socket, on the same machine.

Details: [use cases and principles](architecture/jars/requirements.md#principles).

## What a jar does

- It starts one program, in a terminal of its own, and ends when that program
  has ended.
- It passes the program's output to spyc, and spyc's keys to the program, byte
  for byte.
- It numbers the output and keeps the last of it, so a spyc that comes back can
  ask for what it missed.
- It keeps two things spyc hands it: a snapshot of the screen, which it stores
  and never looks into, and a few labels, such as the tab's name and its
  project.
- It keeps how the program ended until a spyc has read it, or for a time when
  none comes.
- It replaces its own binary with a newer one while the program runs.

All of that is in the jar's memory. Beside its socket it has a lock file, which
shows that it runs, and a short record of how it failed or how its program
ended. A jar that ends well removes all three.

## What a jar never does

- **It draws nothing and answers no question the program asks its terminal.**
  spyc does both. The jar looks at the output for one thing only: the codes that
  turn a keyboard mode (kitty's) on and off, to remember which program did.
- **It types nothing of its own,** with one exception: when its spyc goes in the
  middle of a paste, the jar closes the paste, so that the next keys don't land
  in it.
- **It never starts its program again,** and never runs a second one.
- **It knows nothing of agents, hooks or MCP.** Those live in spyc, so an agent
  whose spyc is gone runs on without spyc's tools until the next one comes.
- **It never listens on the network** and never takes a connection from another
  user.
- **It writes none of the program's output to a file.** Agents print keys and
  tokens.
- **It makes no choices of its own.** How much to keep and how long to wait for a
  spyc are set when it starts.

Details: [the requirements](architecture/jars/requirements.md#requirements),
each with a verdict, and
[what is never in the jar](architecture/jars/requirements.md#never-in-the-jar).

## A program's life in a jar

**Start.** spyc starts the jar and hands it the command, the directory, the size
and a secret token on its standard input, where `ps` doesn't show them. A tab's
jar starts its program once spyc has connected, so that the program's first
questions to the terminal find someone to answer. If a jar can't start, the tab
says why and ends `[not started]`; spyc never starts the program another way
unless you say so.

**Running.** spyc confirms the output it has read. When it falls behind, the jar
stops reading, and the program waits as it would for a slow terminal. spyc
stores a new snapshot after a second of quiet, and every five seconds while
output flows.

**spyc goes.** After a crash or a closed window the program runs on with no
owner, for as long as it takes. The jar keeps the newest 4 MiB of output and
drops the oldest. A `!` capture's jar drops nothing: when it is full it stops
reading, and the command waits. Questions the program asks its terminal meanwhile
get no answer.

**spyc comes back.** `spyc -r` connects, loads the snapshot and reads what was
printed since. If some of it was dropped, the jar says which part, and spyc
makes the program draw its screen again. A spyc that finds a jar nobody owns
offers to take it back or to end it, and `spyc --jars` lists them all.

**Detach.** `^d` frees your terminal and leaves nothing without an owner: spyc
moves into a jar of its own, a session, and goes on owning every tab.
`spyc attach` connects a terminal to that session. `:detach project` and
`:detach tab` do the same for one part of it, and `:attach` brings it into
another spyc.

**Quit.** `Q`, `ZZ` and `:q` end the programs and their jars.

**End.** When the program ends, its jar hands over the last output and the exit
code, then goes. With no spyc there it waits a minute for one. A `!` capture's
jar waits until its output has been read.

Details: [lifetime](architecture/jars/lifetime.md) and, for a user,
[tabs in jars](features/pane.md#tabs-in-jars).

## Who is at the other end

| Role | How many | What it may do |
|---|---|---|
| **Owner** | One at most | Everything: type, set the size, store the snapshot and the labels, answer the program's questions, signal it and ask for an upgrade. spyc is the owner of its tabs, and `spyc attach` of a session. |
| **Reader** | Several | Watch the output, read the snapshot and ask for an upgrade. It never types. |
| **Lookup** | A few at once | Ask the jar one thing, what it is or whether it answers, and leave. `spyc --jars` does. |
| **Program** | The jar's own | Hear when an owner comes and goes, and send the owner away. A spyc in a session uses it for `^d`. |

An owner stays the owner until its connection closes or the jar has heard
nothing from it for ten seconds. Then another may take its place. A second one
that asks meanwhile is refused, never let in beside it.

Details: [who may connect](architecture/jars/security.md#who-may-connect).

## Who may connect, and what that protects

A jar can run commands as you, so it is as private as your shell. Its socket is
in a directory only you can open, and it refuses other users' connections. An
owner and a reader must also show the jar's token, 32 random bytes that spyc
keeps in a file only you can read. The jar knows its own program by its process.
A lookup needs no token, and learns [what a jar tells anyone who
asks](../SECURITY.md#what-a-jar-tells-anyone-who-asks): nearly all of it is what
`ps` and spyc's own files already show you.

- **It guards against** another user of the machine, and an agent or a tool of
  yours that finds a socket and connects to it: without the token it can't type
  or watch.
- **It doesn't guard against** a program running as you that sets out to do
  harm. It can read the token's file, as it can read your shell's. For an agent,
  a sandbox is the guard that holds.
- **A token is full control.** Whoever holds it can be the owner, or have the jar
  run a binary of their choosing. There is no read-only token, so nothing you
  wouldn't let type should have one.
- **A client can't be sure it reached a jar:** a program running as you can put
  its own socket in the jar's place and read what passes.

From another machine you reach a session through ssh, which signs you in as
yourself: `ssh -t HOST spyc attach`. Sharing a tab with another person would take
a gateway in between, which isn't built.

Details: [the threat model](architecture/jars/security.md#threat-model),
[sharing](architecture/jars/security.md#sharing) and, for a user,
[SECURITY.md](../SECURITY.md#jars-and-sessions).

## How a jar upgrades itself

A jar may run for months, through many releases of spyc. After you install a new
spyc, it asks each of its jars to move to the new build, one at a time and never
while the tab's agent is in the middle of a turn. The jar then:

1. runs the new binary once as a check, handing it a copy of everything the jar
   holds. The program is still served meanwhile;
2. stops for a moment, checks once more and starts a helper that keeps the
   connections open;
3. becomes the new binary. The process, the program, the terminal and the
   connections stay the same.

If the new binary fails the check, or the machine is too busy, the old one runs
on and says so. If the new one takes over and then can't go on, it still holds
the program and its terminal, so the program runs on. That jar serves nothing
else, and it ends the program once the last connection it was handed has closed.

The jar is silent in steps 2 and 3. Its own clocks hold step 2 to 15 seconds.
Step 3 is short, but no clock of the jar's bounds it. spyc waits longer than
those 15 seconds before it gives up on a silent jar.

Details: [upgrading, and where each check
runs](architecture/jars/wire-v1.md#upgrading-where-each-check-runs) and
[the time limits](architecture/jars/wire-v1.md#a-jars-time-limits).

## When spyc and a jar are different releases

- **A newer spyc, an older jar.** They speak the older version. spyc asks the jar
  to upgrade when it needs more.
- **An older spyc, a newer jar.** They speak the older version while the jar still
  knows it. Otherwise the jar refuses, spyc marks the tab `[detached]` and the
  program runs on.
- **Starting a jar of another release.** The start names the version spyc speaks.
  A jar that doesn't know it exits before it starts anything.

Details: [meeting another
version](architecture/jars/wire-v1.md#meeting-another-version).

## What is frozen, and what that promises

A spyc can be replaced while its jars run. A jar that was released can't be
fixed from outside: it does what its own binary does, until it upgrades. So the
part of the protocol that reaches and upgrades it is frozen. That is version 1.

**The promise:** every later spyc can reach a version-1 jar and ask it to
upgrade, and every later `spyc-jar` can take over from it, the program still
running.

These never change:

- how a start names the version it speaks;
- the shape of a message, a client's first message and the version in the answer;
- the numbers of the reasons a jar refuses with;
- the request to upgrade and its answer, the commands an upgrade runs and the
  block of state one binary hands the next;
- a lookup, and what the entries spyc reads in a jar's description mean;
- the `SPYC_JAR_SOCKET` variable each program is given.

The rest of version 1 can grow, but only by adding. A message gains fields at its
end. A new kind of message may be skipped by a side that doesn't know it, and a
jar sends one that can't be skipped only to a client that said it knows it. A
change that fits neither is a new version, which a version-1 jar upgrades into.

Not frozen: the wording of what is meant for people, where spyc keeps its tokens
and the crate's Rust API.

Details: [what freezes for good](architecture/jars/wire-v1.md#what-freezes-for-good)
and [how the protocol grows](architecture/jars/wire-v1.md#how-the-protocol-grows).

## Where to find it

| Looking for | Page |
|---|---|
| The principles and use cases U1 to U16 | [requirements.md](architecture/jars/requirements.md#use-cases) |
| R1 to R6, the program | [The program](architecture/jars/requirements.md#the-program) |
| R7 to R8a, its terminal | [The PTY](architecture/jars/requirements.md#the-pty) |
| R9 to R13, the output that is kept | [The event log](architecture/jars/requirements.md#the-event-log) |
| R14 to R16, input and the program's questions | [Input and the program's questions](architecture/jars/requirements.md#input-and-the-programs-questions) |
| R17 to R19, snapshots and labels | [Stored state](architecture/jars/requirements.md#stored-state) |
| R20 to R27, roles, the lease and the token | [Connections](architecture/jars/requirements.md#connections) |
| R28 and R29, what a jar tells its connections | [Events](architecture/jars/requirements.md#events) |
| R30 to R32b, finding a jar and how long it lives | [Discovery and lifetime](architecture/jars/requirements.md#discovery-and-lifetime) |
| R33 to R34, upgrades and capabilities | [The jar itself](architecture/jars/requirements.md#the-jar-itself) |
| Decisions A to N and how version 1 came to be frozen | [decisions.md](architecture/jars/decisions.md) |
| The wire format: every message and the state an upgrade hands on, with sample bytes | [Version 1 on the wire](architecture/jars/wire-v1.md#version-1-on-the-wire) |
| The record a jar leaves when it fails | [A jar's record](architecture/jars/wire-v1.md#a-jars-record) |
| How long a jar may be silent, and how long to wait for it | [A jar's time limits](architecture/jars/wire-v1.md#a-jars-time-limits) |
| The threat model | [Threat model](architecture/jars/security.md#threat-model) |
| What is fuzzed | [Fuzzing](architecture/jars/security.md#fuzzing) |
| Why the jar's code is as it is | [architecture/jar.md](architecture/jar.md) |
| How spyc uses its jars | [architecture/jarred-tabs.md](architecture/jarred-tabs.md) |
