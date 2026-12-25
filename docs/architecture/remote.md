# Architecture: Remote hosts

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): spyc's ssh connection to a
remote host, and its store there.

## One ssh connection, owned off the loop

A remote host (#2182) is reached through one `ssh` `ControlMaster` per host and
spyc (`src/remote/ssh.rs`). Its control socket is under the runtime directory
beside the jars', named for the host and spyc's pid, so two spycs never share
one. ssh expands `%` tokens in a `ControlPath` and in `-S`, so every control
socket path spyc gives it has each `%` doubled: a runtime directory holding one
(`XDG_RUNTIME_DIR` or `TMPDIR`) would otherwise move the socket somewhere else.
It expands `${VAR}` there too and has no way to escape one, so a runtime
directory holding `${` is refused before any `ssh` runs (#2305).

spyc never reads ssh's configuration: the alias goes to `ssh` as written. What
the user's configuration may not decide, spyc's own options do:

- **A helper never logs in.** Every helper runs through the master with `-S`
  and `ProxyCommand=false`: with the master gone a helper fails, and spyc
  reports the link lost, rather than logging in again behind the user's back.
- **No terminal, and spyc's own command.** Helpers take no terminal and no
  escape character, and `RemoteCommand=none` (`remote::HELPER_OPTIONS`), so a
  user's `RequestTTY force` or `RemoteCommand` can't put a line discipline in
  the way or refuse spyc's command.
- **None of the user's forwards.** The master and every helper take
  `ClearAllForwardings=yes`. A `LocalForward`, `RemoteForward` or
  `DynamicForward` in the user's entry for the host belongs to the user's own
  session, which may hold its port already (the master would then fail, as it
  runs with `ExitOnForwardFailure`), and spyc's master holding it would keep it
  from the user's session until spyc quits. The option also clears a command
  line's `-L` and `-R`, so a forward spyc asks of its master, and its cancel, go
  through `Link::forward_command` alone: `ssh <NO_FORWARDING> -F /dev/null -S
  <socket> -O forward|cancel -L|-R <spec> <alias>`. It reads no configuration,
  as a request to a master needs only its socket. The master takes
  `GatewayPorts=no`, so a TCP forward with no address of its own listens on
  loopback alone (#2293).
- **No agent and no X11.** Every `ssh` spyc runs (the master, every helper,
  every `-O` request) starts with `-o ForwardAgent=no -o ForwardX11=no`
  (`remote::ssh::NO_FORWARDING`), put there by the one function that makes them.
  ssh keeps the first value it is given, so a `ForwardAgent yes` in the user's
  entry can't let a program on the host use this machine's agent. `ssh_guard`
  fails on an `ssh` or `scp` made anywhere else, and on an `-A`, `-X` or `-Y`,
  which would turn forwarding on again.
- **No prompt, and no terminal to ask on.** `BatchMode` keeps ssh from asking on
  the terminal spyc draws on, so a host takes a key or an agent. A jump host's
  `ssh` (`ProxyJump`) and a `ProxyCommand` get none of spyc's options, so every
  `ssh` also runs in a session of its own (`setsid`, `remote::own_session`):
  neither it nor what it starts has a terminal to ask on or keys to take, and
  `SSH_ASKPASS_REQUIRE=never` keeps one from asking in a window. A question is
  refused at once and ssh says why.
- **No fork, and spyc's own input.** The master and every helper take
  `ForkAfterAuthentication=no` and `StdinNull=no`. A
  master that forked once it logged in would leave spyc holding a process that
  had exited, and would run on where spyc can't end it. A helper with a
  `StdinNull yes` of the user's would push an empty file. An `ssh` before OpenSSH
  8.7 refuses to run with an option it doesn't know, so each connect first asks
  `ssh` itself, with those options and `-V`, and leaves them out where they are
  unknown: such an `ssh` can't be told either by its configuration.

All of it blocks, so it runs on a worker (`app::remote_host`, the `Effect` →
worker → landing → `Wake` template). The masters sit in a registry the loop and
the workers share, one per host: a connect that finds the host's master still
logging in, another project's say, waits for the answer of the connect that
started it and shares it, never using a master before it answers. A stalled link
is ended by ssh's own keepalive, not by a clock of spyc's.

A master leads the one process group of its session, and spyc ends that group,
so a jump host's `ssh` goes with it. The group's number is the master's pid, which
is spyc's own child and unreaped at every signal, never a name. As no hangup of
the terminal reaches it, spyc itself ends it in each of these:

- a quit, a handover, a terminal seen to close and a panic, through the registry;
- `SIGTERM` and `SIGHUP`, which a closed window or a logout sends: the handler
  that restores the terminal signals each group first, from a fixed table of
  atomics, as it can take no lock.

A spyc ended by `SIGKILL` leaves its masters running until their links end
(#2278). A jump host's own master that the user's `ControlPersist` keeps has
taken itself out of the group, and stays as the user asked.

## The far store

The far side gets the same store the local one keeps (`pane::jar::store`): the
entry named for the target's `spyc-jar`'s hash, written under a temporary name,
its size checked, `0555`, synced and renamed, then run once as `build-info`, so
starter and jar stay one build across the hop. It keeps the local store's rules
too. Nothing there runs until spyc's directories are the far user's own and not
links, and both files are the user's own, not links, not writable by others and
of this build's SHA-256, hashed on the far side. A file that fails is replaced
rather than run; a directory that is a link or another user's is refused, since
spyc can't replace it safely.

A push that stops takes its temporary file away itself: a cut link ends its input,
and it goes as soon as the far `sshd` sees the link gone. Only bash runs an
`EXIT` trap when a signal ends the shell, so the script also traps the hangup, the
request to end and the `SIGPIPE` that an answer written to a cut link brings, and
exits on each; dash, busybox's ash and zsh would leave the file otherwise. A far
shell killed outright, or a far host that loses power, does leave it. A later push
into the same entry takes it away once it is an hour old, as a newer one may be
another push still running.

The scripts that do this are one line with no quote, backslash, `!` or newline,
so the far side's login shell, whichever it is, hands them to `/bin/sh` whole.
That shell's start-up files may print a greeting first (a `.zshenv` or `.bashrc`
does so for a command too), so each script first prints a marker line, and spyc
reads only what follows it.
The far paths in them hold only plain characters (`remote::word`) and are quoted
all the same. Of ASCII, those are letters, digits and `/ . _ - + , : @ =`. Any
other character passes but a control character, C0 or C1, one that isn't seen (a
zero-width or bidi one, a line separator), as the path it is in would read as
another, or U+FFFD, the mark of bytes that weren't UTF-8. A non-ASCII
character holds no ASCII byte in UTF-8, so a far `HOME` of `/home/josé` is a
plain word. Under a GBK, Big5 or Shift-JIS far locale a byte at or above `0x80`
can take the next as its second, but no quote is one it takes, and the ASCII
characters a shell reads that are (`\`, `` ` ``, `|`) are refused, so the closing
quote of a path is never swallowed.

Another target's binaries come from `<prefix>/lib/spyc/targets/<triple>/` beside
`<prefix>/bin/spyc`, with that target's `build-info` written where it was built,
since nothing here can run another target's binary.

An upgrade may replace those files while spyc runs, and what it puts there would
go into the entry named for this build. So spyc opens the file at its own path
and compares its inode and time with the file it started from (on Linux
`/proc/self/exe`, elsewhere the path's file as spyc started). Another file there,
or none, sends nothing for any target, and the message says to restart spyc. Each
binary is opened once, then hashed and sent from that open file, so an install
that renames a new one into place during the push changes nothing.
