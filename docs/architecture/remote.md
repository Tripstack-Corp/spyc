# Architecture: Remote hosts

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): spyc's ssh connection to a
remote host, its store there, and the tabs that run there.

## An agent on a host reaches one tab's door

<!-- SPYC-TRAP: far-agent-bound-by-door -->
**The connection says who asks.** An agent in a remote tab reaches spyc through
a socket on its host, which ssh brings (`-R`) to a socket here that is that tab's
alone: its door (`src/mcp/far.rs`). The door holds the tab's id and host from its
making, and puts them on all it sends the loop. Nothing a message says is asked
about them: a pane id, a tab number or a directory from the far side can only be
refused. The loop looks for that very tab on that host each time (`App::answer_far`)
and never falls back to another tab or project. A door shares no code path with the
local server, which trusts what its clients say of themselves: they are this
user's own programs, and a host's aren't.

<!-- SPYC-TRAP: far-tools-listed -->
**What isn't listed is refused.** `mcp::far::calls::LISTED` names each tool a
far agent may call, and the methods it may use are the arms of one `match`. A
tool added to spyc is refused there until somebody lists it and serves it, and a
test holds the list a second time. The listed ones report for the tab, claim for
the tab and read. A read goes through the host's path map: the path is followed
to where it really is and must be inside the mapped directory, no git folder is read,
whatever its name, and git is asked only of a repository that is whole inside the map.
An answer names a path as the host's or not at all, and a reader's own words for a
failure aren't passed on, as they may hold a path of this machine's. Nor may a pattern feel paths out:
a claim's relative path holds no wildcard, since one such as `*/a*` would meet other
tabs' claims here and tell of them letter by letter, and it spells no host (`gpu:/x`),
which is how spyc keeps a claim on another one. A hook's word on its
conversation or Claude's home is dropped: it names files there, which spyc would
look for here.

<!-- SPYC-TRAP: far-read-runs-nothing -->
**A repository's own files are only words.** Its configuration may put its working folder,
its index or its objects anywhere here, and name programs for git to run. So a far read opens
it by itself (`src/git/reach.rs`), and refuses it unless its working folder is in the mapped
directory, and its git folder, the one its worktrees share, its index, each object store it
borrows from, the files its own settings name and what the links among them lead to are each in
one the map gives. No included configuration is read. Every filter is taken out of the
configuration before a status or a diff, as gix starts a filter's `clean` or `process` for
either, and the answer names each file one was left out of. gix would open a submodule as that
one's own configuration says, filters and all, so it isn't let look into any: spyc opens each
the same bounded way and compares its commit alone. The user's own reads (`gd`, the local tools)
go as git's do. What is left is a link swapped in between the look and the read, by somebody who
can write in the mapped directory here.

**A host can spend only its own tab's share.** Each door bounds its connections, a
message's size, its requests over time, the reads under way and the waits. A read
keeps its place until its answer has gone out, so a reader that stalls holds no
more than that in memory, and a tab's new wait ends its last one in the loop. A
request past the pace waits on its own connection's thread. The loop gets one
request at a time from each connection, and says nothing on the screen of a
malformed one. A tab's reports can notify the user once in five seconds; what is held
back is said once, as the tab stands when those seconds end, or not at all if its agent works
again (`src/app/agent_status/notify.rs`).

**A host's tabs aren't kept from each other.** They run as one user there, who can
open any of that user's sockets, read its programs' environments and type into its
terminals. So a program on a host can speak through another tab's socket on that
same host; what it says is then that tab's, and no other host's or this machine's.

**The socket there goes with what it was for.** sshd leaves a forwarded socket's
file behind, so the sockets are in a directory that a script on the host makes
`0700` and removes once its input ends (`src/remote/tools_dir.rs`), which the
link's end, spyc's and a crash of spyc's each bring about. The door here closes
first, when the tab closes, is passed on or its jar has gone, and nothing that still
reaches the far socket is answered from then on. After a link that dropped, the
take-back opens a new door for the same tab and tells the jar its path by the key it
keeps for its owner's socket (`owner_mcp`), where the far proxy and hooks look. No
saved field and no new jar byte was needed. A host that allows a
connection one session only (`MaxSessions 1`) has its tabs start with no tools. One that
forwards no socket has no tabs at all, as a tab's jar is reached by one too. The tools are tried
once in a start, before its jar is sent for: that jar waits only so long for its tab, so what
failed slowly isn't tried again in the same start. The wait for the directory ends in its time
however the host sends its bytes.

## One ssh connection, owned off the loop

A remote host (#2182) is reached through one `ssh` `ControlMaster` per host and
spyc (`src/remote/ssh.rs`). Its control socket is under the runtime directory
beside the jars', named for the host and spyc's pid, so two spycs never share
one. ssh expands `%` tokens in a `ControlPath` and in `-S`, so every control
socket path spyc gives it has each `%` doubled: a runtime directory holding one
(`XDG_RUNTIME_DIR` or `TMPDIR`) would otherwise move the socket somewhere else.
It expands `${VAR}` there too and has no way to escape one, so a runtime
directory holding `${` is refused before any `ssh` runs (#2305).

The alias goes to `ssh` as written, and spyc connects by nothing it reads in ssh's
configuration. It reads that for two things. One is the names `Tab` offers as a host is
added (`remote::ssh_names`): on a worker, plain files only, up to a limit of size,
depth and number, and nothing leaves it but the names. The other is what `Space h`
shows of where a host is (`remote::address`): the name `ssh` goes by for a short alias, and the
IP address of a host that isn't connected. That is `ssh -G`, on a worker with a
limit of time, while that list is open. It connects to nothing, but runs a `Match exec` of
the user's as any `ssh` does. A name in `user@host` is shown as given. A connected host's IP
address is what the master says it
connected to (`LogLevel=VERBOSE`, `remote::said`), never what the host says of itself.
What the user's
configuration may not decide, spyc's own options do:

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
  That `ssh` may hang too, as a wrapper of the user's may: it is ended with the connect,
  and after 30 s (`remote::alone`).
- **Compressed.** The master alone takes `Compression=yes`, as all else goes through its
  connection, unless the host has `compression = false`; an `ssh` built without zlib is
  asked and spared it the same way (`remote::may_know`, #2833).

All of it blocks, so it runs on a worker (`app::remote_host`, the `Effect` →
worker → landing → `Wake` template). The masters sit in a registry the loop and
the workers share, one per host: a connect that finds the host's master still
logging in, another project's say, waits for the answer of the connect that
started it and shares it, never using a master before it answers. A stalled link
is ended by ssh's own keepalive, not by a clock of spyc's. A host whose link is fine and
where a program hangs is another matter, and each step of a connect has a limit
(`remote::given_up::Waits`): 60 s for an answer, and 180 s from the last of a push that ssh
took. Past it the connect ends, the connection stays for the next one, and what is said is
that the host didn't answer, as what it did is unknown. A helper says nothing of its
own when the master goes, so what a user reads is the master's last word since its login
(`remote/lost.rs`). Where the master stands, only the command there was ended, and spyc
says that instead. One function picks the line for both, and for a login that failed
(`remote/said.rs`): a warning, or the `debug1:` lines of a user's `LogLevel DEBUG`, is shown
only where nothing else was said.

A master leads the one process group of its session, and spyc ends that group,
so a jump host's `ssh` goes with it. The group's number is the master's pid, which
is spyc's own child and unreaped at every signal, never a name. As no hangup of
the terminal reaches it, spyc itself ends it in each of these:

- a quit, a handover, a terminal seen to close and a panic, through the registry;
- `SIGTERM` and `SIGHUP`, which a closed window or a logout sends: the handler
  that restores the terminal signals each group first, from a fixed table of
  atomics, as it can take no lock. A master's process also notes itself, in a page it
  shares with spyc: the thread that starts one may be waiting for `malloc`'s lock, which
  on musl the thread that the handler stopped can hold.

A spyc ended by `SIGKILL` leaves its masters running. The next spyc to make a
connection ends them (`remote/control.rs`): a control socket's name holds the pid of its
spyc and a hash of that spyc's process table, and a master whose spyc has gone from
this table is asked to exit over that socket, with `ssh -O exit`. No pid is signalled,
and what a pid could name wrongly, a container's spyc or a later program with the
number, is left alone. A jump host's own master that the user's `ControlPersist` keeps has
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

**The jar goes first and `spyc` behind it** (`remote/behind.rs`, #2874). A tab needs only
`spyc-jar` there, a thirtieth of the two, so a host is ready once that is in its entry, checked and
run. A thread of the master's then sends `spyc` through a session of its own. What runs
`spyc` on the host takes its path from `behind::entry_of_spyc` alone, which waits for the copy,
says so to the screen through its worker's cooking guard, and fails only when the copy has or the
user gave up. An agent there needs none of this: its hooks and MCP server are the host's own
`spyc`, and they reach this one through the socket ssh brings.

- **Room for keys.** One connection carries both, and what is in it already goes before a key.
  So the copy sends a window of bytes and waits for the script there to say that they came. The
  window grows while the answers are quick and is cut once one is 25 ms later than the link itself
  takes (`behind::Room`): the queue a key meets stays at some tens of milliseconds, whatever the
  link carries. What the link takes is asked every 15 seconds, by one block that goes alone.
- **Few programs started there.** A program can take 10 ms to start on a busy host. So one `cat`
  takes all of the copy, and a loop beside it says every 20 ms how large the part is. What came in
  between is reckoned here (`behind::UnderWay`).
- **A cut copy is taken up again.** The part stays in the entry as `.spyc.part`, a name nothing
  runs, and the next copy asks its size and sends the rest. The whole is hashed there before it is
  renamed to `spyc`; one whose hash is wrong is removed, and sent from its start.
- **One sender at a time.** A script holds `.spyc.sends` in the entry, with its own number in it.
  Another, of a second spyc or a second host name for that home, watches the part instead and
  takes over once it hasn't grown for 10 seconds, or for two minutes while the whole part is hashed
  and synced. Whoever goes on with a part does so with a copy of it, as a write of the one before
  may still be on its way to the old file. It says a word before that, as the host is ready at the
  first one. A disk with no room for both has the program sent from its start. If the first wakes
  again it finds its number gone and watches in turn.
- **Nothing waits for it.** The session is a helper of the master's, so it ends with it at a quit,
  a `^d` or an `:upgrade`, and the part is good for the next. No entry is ever removed, so a
  jar of an older build keeps the `spyc` beside it. Only the part of a build that was given up
  goes (`bootstrap::PARTS`): the push of a new build removes each that no lock holds and nothing
  has written to for a day.
- **A host with one session for each connection** (`MaxSessions 1`) would have no session left for
  a tab. The copy has begun when the next question to the host is refused, and is then sent whole
  before the host is ready. The question after it is asked once more if it is refused too, as the
  host may not have let go of the copy's session yet.
- **Given up only where it stands still.** A copy whose bytes still come has no limit, however
  slow its link. Its time, 180 s, starts again with each part of it that the host says it has, and
  with each word about another spyc's copy that it waits for. So it ends one whose `cat`, hash or
  `sync` hangs. The background copy is tried again like any that failed, and who waits for `spyc`
  hears why. Where it goes before the host is ready, the connect ends, as it does for a push.
- **Who ends it.** A disconnect does, as it ends the connection. `Esc` on a connect does only
  while the connect itself waits for the copy: on a host with one session, or before its first
  word. A host that is ready has no connect left to give up. The part stays there either way.

<!-- SPYC-TRAP: far-script-ends-with-its-link -->
**A connect's script ends with its link, and what hangs in it too.** So does the script that
takes `spyc` behind the jar. `sshd` ends no
command when its session closes, so each connect to a host where `uname`, `sync` or a hash
program hangs would leave one more there. A process beside each script writes an empty line
to its standard output once a second, and spyc drops those lines: none is read as an answer,
nor as a part of `spyc` that came. The process reads nothing, so what is sent to a script all
reaches its `cat`. `sshd` closes that output
once the `ssh` that asked has gone, where a host's OpenSSH is told so; another server may
do it only as the connection ends. It doesn't close the standard error while the connection
stands. When the write fails, the process ends its process group, which `sshd` made for
that command: it asks first, and kills what is left once the script's shell has ended, or after
30 s, as a busy host may take its time to remove a half-sent file. A program that the start-up files of the
login's shell left in that group goes too. It can't end a program stuck in the kernel, and
a start-up file that itself hangs comes before the script does.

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
since nothing here can run another target's binary. `scripts/release-targets.toml` names
the targets for the release, and `scripts/release_archives.py` puts them there: a
test in `src/remote/binaries.rs` packs an archive of stand-ins, unpacks it and looks
them up. Every way of installing keeps the two together: one archive, one Homebrew
keg, a `spyc-targets` package that depends on one exact `spyc`, and a `make install`
that takes another build's away. Where they still differ, as after a new `spyc` and
`spyc-jar` alone were copied over a release's, spyc refuses: the commit in that
`build-info` must be its own (`binaries::same_commit`). It compares no build time, as
each target is built apart, and so can't tell two builds of one commit whose
uncommitted changes differ. A spyc built outside git knows no commit, and sends no
other target's.

An upgrade may replace those files while spyc runs, and what it puts there would
go into the entry named for this build. So spyc opens the file at its own path
and compares its inode and time with the file it started from (on Linux
`/proc/self/exe`, elsewhere the path's file as spyc started). Another file there,
or none, sends nothing for any target, and the message says to restart spyc. Each
binary is opened once, then hashed and sent from that open file, so an install
that renames a new one into place during the push changes nothing. A host that has
this build already needs none of them: spyc keeps the hashes it learnt before the install
(`bootstrap::Builds`), and checks the host's files by those.

<!-- SPYC-TRAP: far-build-run-where-checked -->
**The build is run from where it was checked.** A check of a path and a run of
the same path are two lookups, and whoever can write a directory on the way can
swap one between them. So the script that runs the far `spyc-jar` goes into its
store entry first, checks the directory it is in and the file there by
`./spyc-jar`, and runs that name (`bootstrap::in_its_entry`): the entry it
checked is the one it stands in, whatever its path names by then.

## A folder there, in a column

`:cd host:/dir` shows a folder of a host's in a column, read only. The host's own `spyc`, the
build the connection put there, lists it (`remote::far_list`, `spyc --far-list`), so no shell
there reads a name. The answer ends with its count of names: one cut short is no answer, and never
a short or an empty folder. It runs ahead of the state directory's own check, which closes that
directory to other users: a listing changes nothing on the host. `navigate::far_folder` asks on a worker, as any folder that opens.
What a Mac there has in name only is marked by the flags of the look the listing takes at each entry
anyway. A read of such a file (`remote::files`) asks macOS's `stat` for its flags first, and only
where the host is a Mac: the script says that the file has to be fetched, and the wait for it has
no limit until the file's own line comes. A lost link or `Esc` ends it.

`F` there is the same program again, `spyc --far-find` (`remote::far_find`). Its names come as they
are found, so it needs an end of its own: closing the finder ends the `ssh`, and the search on the
host ends at its next write, never more than 200 ms away. It stops by itself after 25 seconds, also when spyc
was killed and could end nothing. A disk that has stopped answering holds it in the kernel, where
neither reaches it until the disk answers.

`L` and `:filetype` there ask the same way (`remote::far_tell`, `spyc --far-tell`). The question
goes on standard input, after a mark, since the names of a whole folder can be too long for a
command line. The answer is bounded and refused whole if it breaks its form. All text in it, such
as a file's type or a link's target, is escaped and cut. The table and the tree are laid out here,
by the code that lays out this machine's. While it counts a folder's sizes it says how far it is, so once the local `ssh`
has gone its next write fails and it ends.

<!-- SPYC-TRAP: far-path-root -->
**A far path is held as one that can't be here.** The column's folder and its rows are paths
under `/dev/null/spyc-remote/<host>/`, and `/dev/null` is no folder: whatever takes such a path
for one of this machine's finds nothing and changes nothing. Held as `/srv/app`, a key that
forgot where the column is would delete the `/srv/app/a.rs` that is here. The user is told
before that: `state::far` decides each key, command and binding by name, and `app::effect::far_route`
looks at each effect before it runs. What needs a folder of this machine, the process, a save, a
script's tab, takes `Commander::local_dir`.

A new tab of the user's opens on that host, in the folder shown (`app::remote_tabs::new_tab`), by
the path's own bytes. The host is asked first which of three folders its user can go into: the
tab's own, the project's by the `map`, or the home (`remote::first_folder`). The start then names
that one, so what the host, the mark and the next save say is where the program is.

## A tab there, started once

A remote tab's program runs in a `spyc-jar` on the host, started detached over
the master with the start on its standard input, and reached through a
Unix-socket forward (`-L`) the master carries. The forwards listen in
`remote/` beside the local jars' directory, so nothing that sweeps this
machine's jars reads one. Each spyc's master listens at a path of its own there: ssh
takes a path that is there already for its own, so with one path between two spycs a
tab that left for another session and came back would find its forward taken and then
dropped. A jar's token is kept by its host and socket alone, the same for them all. `pane::jar::remote::FarTab` is what the tab keeps, and
`FarStart::run_far_start` its start, on a worker.

<!-- SPYC-TRAP: remote-start-once -->
**A start is sent once, and only its host says what became of it.** The answer
to a start can be lost with the link after the program began, so a start with no
answer is never read as not started. Its name, its socket there and its token
are chosen here and kept before it is sent: in the tab, which the next save
reads, and in a file of its own (`remote/mark.rs`), which covers a spyc that dies
before that save. The host keeps one directory for each start, by that name,
which `mkdir` lets only one of two make: the start makes it before it runs
anything, and a question about a start that never came makes it instead, so that
start, come late, runs nothing (`remote::far_jar`). The jar holds its program
until its owner connects, so one no spyc takes ends having run nothing. A
command that gives an agent a prompt is part of the same promise: a restore only
takes such a tab back (`Why::OnlyBack`), as starting it would send the prompt
again.

A tab that closes as its start waits for a silent host gives that wait up (below,
`remote/given_up.rs`), and a start sent and given up is one with no answer. So a closed
project opens again at once (#2764), and its tab asks the host by the name that was
kept. The end the close began stops there, as the program is that tab's again
(`remote/end.rs`).

<!-- SPYC-TRAP: remote-gone-on-evidence -->
**A jar there has gone on its host's word alone.** Nothing on this machine says
it: the forward's socket stays while the jar has gone, and goes with the master
while the jar runs, and a pid there names something else here. The host reads
the jar's lock and, with its files gone, the process its start named. Anything
less is unknown, and the tab asks again for as long as it is open. Until then the
token, the mark and the saved socket all stay.

A jar gone isn't a program gone. Each program first notes its own pid and start
time in its start's record, then `exec`s, so the host can look for that very
process once the jar has ended, and for what it left in its session when the jar
was killed rather than ended. Nor does a host with no record of a start speak for
the one that ran it. A start's name opens with a hash of the far boot it was sent
to, then has a few digits of its tab's, by which an agent there knows its own tab's jar
while that is slow or not told its tab yet (`jar::far_name`), and its record holds the boot, the pid namespace and the machine. So another
machine behind the name is told from the first, a shared home included, and a
restart of the same machine is told from both: every program of that boot has gone.
No saved field was needed, as the save already names the jar and whether its
program ran. What is left is a `Doubt`: the tab stops there, keeps naming the
program in every save, and only a yes to that very doubt starts another. A
doubt that a later look settles, the host having the jar after all, takes the
program back.

A jar lets an owner go that it hears nothing from for 10 s, and ssh's keepalive gives
a silent link 45 s. So a link that stands still between the two takes every tab's
connection and leaves the ssh connection, and one that stands still for longer takes
both. Either way the loop takes the tab back (`remote/back.rs`, `Why::Back`), for any end
of the connection that spyc didn't make and that isn't the program's. That
take-back asks the host about the jar the tab names and attaches to it with the token
the tab has kept. It starts nothing, so a program that ended meanwhile is said to
have ended, on the host's word, and is left at that. It takes nothing from another
owner either: one that names itself as another spyc, or a terminal that gives no name,
keeps the program, and the tab stops asking. An owner that came and went before
the host was back can't be told from this spyc's own lost connection, as a jar says only
that its owner closed or fell silent, so the tab takes the program back.

A host that can't be reached is tried by one try for all its tabs (`src/remote/away.rs`),
the pause between two tries growing from 1 s to 30 s. A connection that ends as
soon as it is made doesn't start the pauses over. The tabs' workers sleep on a condition variable
between tries and wake nothing else, and a tab's screen changes only when what it says
does. The pauses pace the tries and decide nothing: no number of failed tries says that
a program has gone. ssh runs with `BatchMode` and in a session of its own, so it can't ask
on spyc's terminal. Where it would (a password, a passphrase, a host key), the tries
stop (`Failure::would_ask`), as one after another may lock an account, and `^a R` has the host
tried again. While ssh lives the jar is asked again, for as long as it takes. A link can stand
still again in the middle of a hello, and the jar answers one it didn't get whole with
`INVALID`: that refuses nobody, so the take-back asks again. Any other refusal is final.

A host the user disconnects is marked so before its connection ends (`Hosts::cut_off`,
`src/remote/standing.rs`), and `Hosts::master`, the one place a connection starts, refuses
it under the lock that ends the old one. So a tab's wait, a close and an agent's read are
all refused, and only what the user asks for (`Hosts::ask_for`) takes the mark off. The
old connection stays registered until its `ssh` has ended (`Master::leaving`): the host's
next one listens on the same socket path, which that end removes, so it waits. A connect
that a disconnect cut short, the user having asked for the host again since, is made
again by the same worker (`bootstrap::connect`). The picker's look at a host waits for no
lock and asks no host.

What else runs on a host is its own `spyc --jars-json`, run from the checked store entry
(`remote::programs`) through the connection that is there. The picker asks each connected
host once, on a worker each. The `ssh` is ended after 15 s or 1 MiB, and that is no answer:
nothing concludes from it that a program has gone. Each jar the reply names is matched, by
its socket, to the token and the mark this machine keeps (`jar::remote::kept`), so a host's
word alone opens nothing. The mark also keeps the tab's id, its command and its directory
as they were sent, and those are what an opened tab has: `^a R` goes by them later, and
would else run what the host said. One that is opened is taken back and never started
(`Why::Found`), whatever its tab's mark names by then. One that proves to be another spyc's
is ended by no close of the tab here.

A jar with no owner isn't always free: a session that disconnected the host, or lost it,
still has a tab waiting for it. So the last save of each other session running here is
read too (`project_move::others`), and a jar one of them names is asked of that session.

A start whose tab goes gives up the `ssh` it waits for at once (`src/remote/given_up.rs`):
a script's, its own child, is ended, and says no more of the host than a lost answer does.
A login is shared, so each who may use it is counted (`Wanting`): a tab that waits
for the host, and the end of a closed tab's program. One who leaves it leaves it to the
others, who go on with the same login, and the last to leave ends its `ssh`. Where the
host's name moves to another address, they are counted with the login they wait for. A try given up
isn't counted as one that failed. `:q` counts as leaving for a tab whose start still waits
for a connection: nothing was started there, so its program is left, named with its
host, and the save has the next spyc ask for it. Past that, a quit waits for the host to
say what ended, as `^d` and `:upgrade` do for a tab closed just before, and a `^c` leaves
that (`App::ctrl_c_leaves_far`). A closed tab's start asks its jar for nothing more
(`FarTab::asks`), and one that has asked by then lets the jar go as spyc's process ends.

What was typed and not answered for is counted on the connection
(`link/undelivered.rs`), whether it never went or may have gone. The first kind goes to the
take-back's stand-in, which holds it with what is typed meanwhile and sends it once, to
the program taken back. The second is said to be lost and never sent again, as nobody can
tell what the program had. `^d`, `:upgrade` and `:detach` ask by both counts. A key the jar
has answered for is in the jar, and isn't counted.

<!-- SPYC-TRAP: remote-never-local -->
**A remote tab is one whatever its pane shows.** `TabInfo::far` holds the host
from the tab's making to its close, over a stand-in, a failed start and an ended
program, and a save, `^a R`, `^a F` and a restore read that and never the pane. A
restore, a restart or a fork that took it for a local tab would run its command
here, in this machine's directories. Its saved record is `remote`, and one that
can't be read whole is still a remote tab's, and starts nothing. A 3.0 spyc reads
no `remote`, so the same save sets `copy_of` to the host, which has it hold the tab
unstarted. A tab's saved `jar_socket`, `jar_process` and `jar_program` are this
machine's, so a remote tab saves none and none is read for it.

<!-- SPYC-TRAP: remote-env-is-the-hosts -->
**The program gets the host's environment.** A local path, an agent socket or
spyc's own MCP socket names nothing there, or something else. So the start carries
`TERM` and `COLORTERM`, beside what the host's own login gives, and, when the
tab's agent has a socket on the host, that path and the tab's id
(`SPYC_MCP_SOCK`, `SPYC_PANE_ID`).

A tab that leaves for another spyc (`^d`, `:upgrade`, `spyc/release`, `:detach`) has
its half marked passed on before it is dropped (`TabEntry::lets_far_go`): severing
its jar's connection, enough for a local tab, would leave its close to end the
program through the host. A start on its worker then sends nothing more, and a
connection it has just made is severed as it is made, or by the let-go.

A path the tab printed is read on its host (`remote::files`, `app::navigate::far`), and the
host is taken for hostile. The script it runs is fixed: the paths go to it on standard input,
one a line, so no shell there reads a name, and each begins with `/`, so no program there
takes one for an option. A start-up file of the login shell there reads the same input before the
script does, so the paths come after a mark, a line no other question has, and each has its number
on its own line: a line taken from the question makes no path answer for another, and an answer
that doesn't say the mark back is refused. Its answer is the number of one of those paths, a
letter for what is there and the bytes, so a host can lie about a file's content but can't name
another path. The read is an opening of the list's like any folder's: on a worker, with `Esc` to
give it up, and bounded by time, by the bytes that came and by whether anyone still wants it, the
end of each being the end of its `ssh`. The view is built from the bytes in memory, so no copy is
left on this machine however spyc ends. What it takes is bounded too, for a file here as well: a
page or JSON can grow many times over as it is laid out, so it is laid out in a room that is a
share of its size, and shown as plain text when it takes more (`ui::room`). A large file is
shown as plain text first and laid out behind (`pager_handler::loading`), which ends once its
view is gone. The folder a relative path starts from is the one the tab's jar says
its program is in (`program_cwd`, which `describe` has always answered), so neither the wire
nor the save says anything new. A path that can't be shown as itself is never asked about.

What a tab may run there is ended by one pane of it. A close, a quit and `^a R`
each mark the old pane's half as passed on or closed under one lock before
anything ends, and a start in flight asks that lock before it names a jar and
before it takes one, so it can't start a program its closed tab would leave. The
end is asked of the jar as its owner, and is believed once the host says the jar
has gone. A quit waits for that as it waits for a local close, and names the tab
and the host when it can't be had. That wait could be as long as ssh's keepalive on a link
that stands still, so 10 s bound all that a quit waits for other hosts alone (`FAR_WAIT`,
#2805), and a `SIGINT` ends it sooner. Both are for other hosts' programs, which the save
keeps, and never for this machine's, which nothing would end later (#2468). A quit asks
every tab on another host to end before it waits for any, and sees them out together
(`closes::end_each_at_quit`), so a host that stands still costs what one tab there does and
holds up no other host's. A shell's jar is asked first whether the shell is itself in
front (#2650), and those answers are waited for side by side too, so a shell whose host
says nothing gets a `SIGTERM` and one beside it on a host that answers its hangup. The
jar of a line of several commands is asked too (#2843). Where less than that takes is left
of the bound, the answer has half of it, so the program still has time between its
`SIGTERM` and its kill. One left by a `SIGINT` before its answer came is told nothing. A
handover's wait, for closed tabs alone, has the `SIGINT` and no bound. The masters end
after those, not before.
