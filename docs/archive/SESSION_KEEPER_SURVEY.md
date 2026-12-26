# What other session keepers got bitten by: a survey for spyc 3.0

> **Sorted into issues — archived as historical record.** Its gaps became #1845,
> #1848–#1855 and #1863–#1868, and G10 went into #1847. Those issues say what
> is still open.

Every spyc reference here is at `main` `e082fc408`. Each row has a status:

- **Shown**: a run showed it, and the run is described in "What was run".
- **Read**: confirmed by reading the code or the issue, not run.
- **Not shown**: neither; a reasoned guess, or a check still to do.

## What was read and what was run, and the limits

What was read:

- **tmux** at `ad13dba9`: `CHANGES` (by keyword), `compat/systemd.c`, `server.c`, `options-table.c`, and 77 issues on its tracker.
- **shpool** at `80e21b92`: the README and parts of `libshpool`, the titles of all 122 issues on its tracker, and 55 of them in full.
- **abduco** at `8c32909a`: the socket code in `abduco.c`.
- **dtach** at `b027c27b`: all of its code, and the change history in its README.
- **GNU screen**: the manual's "Known Bugs" and "Invoking Screen" pages only. Its FAQ couldn't be reached.
- **spyc** at `e082fc408`: every spyc reference below was checked there.

What was run, in a Linux container (aarch64, musl, no systemd), against a debug build of `spyc` and `spyc-jar` at `e082fc408`:

- **The G1 probe.** spyc ran in a pseudo-terminal at 100×30 with one startup tab. The tab's program was a Python script, not a shell. The script recorded what it and a child of its own saw, then waited for a `SIGWINCH` that left its terminal at least 20 columns wider. The driver then resized spyc's terminal to 160×40, and the script recorded the same again. The program's parent was `spyc-jar`, so it ran in a jar. spyc's environment carried made-up `NOTIFY_SOCKET`, `INVOCATION_ID`, `LISTEN_FDS`, `LISTEN_PID` and `DISPLAY` values, which the probe also recorded (N8, G3).
- **An N6 attempt.** spyc was detached with `^d`, then reached with `spyc attach`. The detach key went in before the client was ready, and the client drops keys typed in that window by design, so this run settled nothing. It was not run again.

What was run by hand on a Mac, with macOS 26.7.3 (25G342):

- **The G6 check on 26.7.3.** spyc ran a tab with `bash` running `htop`, first in iTerm and then in Terminal.app. Each app was quit. Each time the jar, `bash` and `htop` lived on under `launchd`; spyc ended with the app.

Nothing was run on macOS. Nothing was run with systemd. A home shared between two machines (G5) couldn't be imitated in one container: it can't mount a `/proc` of its own, so a second "machine" would still see the first one's processes. G5 was later shown with two containers sharing one home volume, in #1848.

Findings are behaviours and tests. No code from these projects is copied here; screen and dtach are GPL.

## Headline

- **Most of the first survey held.** Every reference to another project checked out at the commits above. Three spyc claims needed correcting. `POSIX_SPAWN_CLOEXEC_DEFAULT` (row A9) covers macOS only. The KillUserProcesses limit that G2 asked to document is already in the user docs (`docs/features/projects.md:317-325`). And G1's lines do carry a reason, in the commit that added them.
- **G1 is shown.** After a resize, a child of a tab's program still reads the starting `COLUMNS` and `LINES`. Python's `shutil.get_terminal_size()` then reports the old size.
- **The trackers added three findings that can lose or duplicate work, or touch what a version-1 jar does.** None was shown by the survey's own runs; G5 has been shown since, in #1848:
  - **G4:** on Linux a jar inherits spyc's descriptors that aren't close-on-exec, keeps them for life and hands them to its program. The owner ruled it outside the version-1 jar's surface: the fix is in spyc, and a jar keeps the strays only until its program ends. It is its own issue for 3.0.0 final.
  - **G5:** with a home shared between two machines, a spyc on one machine forgets the other machine's live session token. A restore there starts that session's programs a second time. Shown since, in #1848.
  - **G6:** one report for macOS 27 says quitting the terminal app sends `SIGTERM` to every process it started, which would include jars. Not reproduced on macOS 26.7.3: there the jars lived on.
- **G7 is shown.** A service manager's variables (`NOTIFY_SOCKET`, `LISTEN_FDS` and the rest) reach every jarred program. tmux strips them.

## A. Already covered in spyc

| # | Failure class | Seen elsewhere | spyc at `e082fc408` | Test that fails without it | Status |
|---|---|---|---|---|---|
| A1 | A cleaner of the temporary directory deletes the socket; the server runs on, unreachable | tmux recreates its socket on `SIGUSR1` ([`CHANGES:3146`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L3146)); a cleaner removed tmux sockets after ten days ([tmux#4640](https://github.com/tmux/tmux/issues/4640), [tmux#2222](https://github.com/tmux/tmux/issues/2222)) | The jar checks its socket once a minute and binds it again (`crates/spyc-jar/src/jar/mod.rs:789-792`, `826-866`). It also freshens both files' times (`crates/spyc-jar/src/lock.rs:164-173`); `docs/features/pane.md:391-396` | `tests/jar_process.rs:1551` `a_jar_whose_socket_was_deleted_binds_it_again`; `tests/jar_process/cleaner.rs:51` `a_jar_keeps_its_files_from_looking_old_to_a_cleaner`; `tests/jar_process/lock.rs:136` | Read |
| A2 | Logout removes the runtime directory | Common under systemd-logind | SPYC-TRAP `jar-address-back-soon` (`ARCHITECTURE.md:1401-1412`; `crates/spyc-jar/src/jar/mod.rs:888-906`) | `tests/jar_process/socket_dir.rs:57`; `src/app/harness_tests/never_twice.rs:1066` `a_restore_after_a_quick_relogin_never_starts_the_program_twice` | Read |
| A3 | Socket path too long for `sun_path` | abduco returns `ENAMETOOLONG` ([`abduco.c:239-241`](https://github.com/martanne/abduco/blob/8c32909a159aaa9484c82b71f05b7a73321eb491/abduco.c#L239-L241), [`360-363`](https://github.com/martanne/abduco/blob/8c32909a159aaa9484c82b71f05b7a73321eb491/abduco.c#L360-L363), [`374-377`](https://github.com/martanne/abduco/blob/8c32909a159aaa9484c82b71f05b7a73321eb491/abduco.c#L374-L377)); dtach retries from inside the directory ([`master.c:188`](https://github.com/crigler/dtach/blob/b027c27b2439081064d07a86883c8e0b20a183c9/master.c#L188)) | A session's name is checked against its socket's length, with a clear message (`src/pane/jar/session.rs:289-300`). A tab's socket is a 16-digit hash (`src/pane/jar/place.rs:77-92`), but its directory isn't bounded: see N9 | `tests/session_jar.rs:1001`; `src/pane/jar/session.rs:710` | Read |
| A4 | Socket directory owned by someone else, or open to others | tmux refuses "unsafe permissions" ([tmux#1215](https://github.com/tmux/tmux/issues/1215), [tmux#3216](https://github.com/tmux/tmux/issues/3216)) | Owner and mode are checked, and the message names the directory, its owner and its mode (`src/pane/jar/place.rs:192-217`; `crates/spyc-jar/src/cli.rs:217-232`) | `src/pane/jar/tests.rs:554`; `tests/jar_process.rs:1697`; `tests/jar_process/socket_dir.rs:10` | Read |
| A5 | The SSH agent's socket goes stale after a reattach from a new login | tmux's `update-environment`; shpool links one per session ([`server.rs:593-619`](https://github.com/shell-pool/shpool/blob/80e21b920ce8c0d3602cdeee7138a92843e43f65/libshpool/src/daemon/server.rs#L593-L619)) | Each tab's `SSH_AUTH_SOCK` is a link that spyc points at the attaching terminal's agent (`src/pane/ssh_agent.rs:1-17`; `src/pane/launch.rs:106-109`). Other variables: G3. Cleaners: G13 | `tests/jar_adopt.rs:1934` `a_tabs_ssh_agent_follows_the_terminal_that_attaches`; `src/pane/ssh_agent.rs:166` | Read |
| A6 | Out of descriptors in the accept loop: spin or die | tmux backs off for a second ([`server.c:394-397`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/server.c#L394-L397)); tmux spun at 100% when descriptors ran out ([tmux#14](https://github.com/tmux/tmux/issues/14)) | A spare descriptor is held for `accept` (`crates/spyc-jar/src/jar/accept.rs:355-372`); a connection with no room waits its turn | `tests/jar_process/room.rs:21` `a_connection_the_jar_has_no_room_for_waits_its_turn`; `tests/jar_process.rs:2338` | Read |
| A7 | The server pins, or starts in, a directory since deleted | tmux started panes in a deleted directory ([tmux#5473](https://github.com/tmux/tmux/issues/5473)) | The jar works in `/` (`crates/spyc-jar/src/cli.rs:181`) | `tests/jar_process/program_start.rs:32`; `:229` `a_jar_starts_from_a_directory_since_deleted` | Read |
| A8 | The program inherits odd signal settings | tmux resets `SIGCHLD` after a fork ([`CHANGES:2967`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L2967)); dtach let its program inherit an ignored `SIGPIPE` (commit `35219aa`) | Every signal at its default and the mask empty (#1696; `crates/spyc-jar/src/pty.rs:74-170`) | `tests/jar_process/program_start.rs:125`, `:140`, `:166` | Read |
| A9 | Descriptors leak into the program | shpool's shells inherit its PTY descriptors ([shpool#369](https://github.com/shell-pool/shpool/issues/369)) | **macOS only:** spyc starts a jar with `POSIX_SPAWN_CLOEXEC_DEFAULT` (`crates/spyc-jar/src/spawn.rs:195-197`), and a program never starts while the jar takes a connection (#1614). On Linux: G4 | `crates/spyc-jar/src/spawn.rs:336` (macOS only); `tests/jar_process/program_start.rs:369` | Read; the first survey's claim held only for macOS |
| A10 | Client and server of different versions | tmux: a protocol bump means restarting the server ([`CHANGES:2608`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L2608), [`3865`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L3865)); a client hung on a mismatch ([tmux#2189](https://github.com/tmux/tmux/issues/2189)) and was locked out after an upgrade ([tmux#4356](https://github.com/tmux/tmux/issues/4356)). shpool warns and carries on ([`protocol.rs:142-184`](https://github.com/shell-pool/shpool/blob/80e21b920ce8c0d3602cdeee7138a92843e43f65/libshpool/src/protocol.rs#L142-L184), [shpool#377](https://github.com/shell-pool/shpool/issues/377)) | Versions and capabilities in `hello`; a jar exits 75 for a wire it doesn't speak; upgrade in place | `tests/jar_process.rs:939`, `:1663`, `:1079` | Read |
| A11 | A slow client | tmux pauses or backs off ([`CHANGES:1355`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L1355), [`2502`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L2502), [`2911`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L2911)) | An acknowledgement window inside a bounded ring; a reader that falls behind is told what it missed | `tests/jar_process.rs:2413`, `:2538`; `tests/jar_compat.rs:261` | Read |
| A12 | macOS: losing the starting app's identity (privacy grants, Keychain) | Reported against another tool | A spike checked it (`docs/competitive/herdr.md:192-195`) | **None.** A cover with no test | Read (the spike's result, not re-run) |
| A13 | A program's exit is lost, or never reaped | shpool left a record `kill` couldn't remove ([shpool#412](https://github.com/shell-pool/shpool/issues/412)); tmux's `splitw -W` exits 0 when its pane is killed ([tmux#5642](https://github.com/tmux/tmux/issues/5642)) | A waiter thread reaps the program; its exit is kept until an owner acknowledges it | `tests/jar_process.rs:805`, `:2480`, `:2520` | Read |
| A14 | An interrupted system call ends a session's thread | shpool treated `EINTR` from `poll` as fatal ([shpool#442](https://github.com/shell-pool/shpool/issues/442)) | `EINTR` is asked again in every wait | `crates/spyc-jar/src/jar/mod.rs:916`, `:947` | Read |
| A15 | A spin after the program hangs up, or on end-of-file from standard input | shpool ([shpool#304](https://github.com/shell-pool/shpool/issues/304), [shpool#243](https://github.com/shell-pool/shpool/issues/243)) | The pump stops at end-of-file or an error; the attach client needs a terminal and ends on a zero-byte read | **None found** | Read |
| A16 | One attach inside another | shpool ([shpool#61](https://github.com/shell-pool/shpool/issues/61)) | Refused unless forced | `tests/session_jar.rs:886` | Read |
| A17 | A dead client holds the server | tmux sat at 100% on a dead client ([tmux#5455](https://github.com/tmux/tmux/issues/5455)) | A silent owner loses its lease after its deadline; every send to a gone peer answers `EPIPE` | `tests/jar_process.rs:886`; `src/pane/jar/tests.rs:2483` | Read |
| A18 | A name with a `/` reaches a path | shpool hung on `attach /` ([shpool#362](https://github.com/shell-pool/shpool/issues/362)) | Names are reduced to `[A-Z0-9_]`; a tab's socket is a hash | `src/pane/jar/session.rs:710` | Read |
| A19 | The process is wedged by unbounded output kept for replay | shpool grew past 10 GB ([shpool#72](https://github.com/shell-pool/shpool/issues/72)) | The ring is bounded, and a window must fit inside it | `tests/jar_process.rs:2413` | Read |

## B. Gaps

### G1. `COLUMNS` and `LINES` are fixed in the program's environment (shown)

- **spyc:** `PtyHost::spawn` sets `TERM`, `COLUMNS` and `LINES` (`src/pane/pty_host.rs:239-241`), and the same environment goes to a jarred program (`jar::spawn` at `:253-261`).
- **Shown:** at the start, the program and its child saw `COLUMNS=100` and `LINES=20`, matching the PTY. After the resize the PTY was 160×27 (`stty size` in the child said `27 160`), but the child still read `COLUMNS=100` and `LINES=20`, and `shutil.get_terminal_size()` reported `(100, 20)`.
- **Why spyc sets them:** they came in with commit `157ebd509` ("align pty spawn size", 2026-04-16), whose only reason is "Ensure the child sees correct terminal type and dimensions". They moved into `PtyHost` with `ef4937a29` (v1.5). Nothing in spyc reads them, and the PTY has its size before the program starts: the jar sizes it (`crates/spyc-jar/src/pty.rs:42-51`), and so does portable-pty without a jar. Nothing found depends on them.
- **Elsewhere:** tmux sets neither (no match for either name in its C sources).
- **Suggested fix:** stop setting both. Test: a child of a non-shell tab program reads the new width after a resize.

### G2. On Linux, a jar lives in the cgroup of whatever started it (not shown)

- **spyc:** no cgroup or scope handling. `setsid` (`crates/spyc-jar/src/cli.rs:186-194`) leaves the login session, not the cgroup. `ARCHITECTURE.md:1405` relies on `KillUserProcesses=no`. The user docs already say how a session survives `KillUserProcesses=yes` (`docs/features/projects.md:317-325`); they say nothing of the OOM daemon.
- **Elsewhere:**
  - tmux moves each pane into its own scope and sets `OOMPolicy=continue`, with the reason written down ([`compat/systemd.c:133`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/compat/systemd.c#L133), [`172-175`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/compat/systemd.c#L172-L175), [`206-215`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/compat/systemd.c#L206-L215); [`CHANGES:974`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L974)).
  - tmux also works around systemd killing panes early at shutdown ([`CHANGES:422`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L422)).
  - On the trackers: tmux servers killed at logout ([tmux#3245](https://github.com/tmux/tmux/issues/3245), [tmux#3049](https://github.com/tmux/tmux/issues/3049), and [tmux#1307](https://github.com/tmux/tmux/issues/1307) under elogind), and a whole server taken by one OOM kill ([tmux#4151](https://github.com/tmux/tmux/issues/4151)). shpool lost every session four times in an afternoon when one job's OOM kill stopped its unit ([shpool#464](https://github.com/shell-pool/shpool/issues/464)). shpool's install asks for `loginctl enable-linger` ([`README.md:34`](https://github.com/shell-pool/shpool/blob/80e21b920ce8c0d3602cdeee7138a92843e43f65/README.md#L34)).
- **Where a jar lands (read in spyc; the systemd side is how systemd places processes, not shown):** a jar is spyc's child, so it joins spyc's cgroup. On a desktop that is the terminal's own scope (for example `app-…-<terminal>-….scope` or `vte-spawn-….scope` under `user@UID.service`). From an SSH login it is the login's `session-N.scope`. systemd-oomd and `OOMPolicy=stop` act on a whole cgroup, and `KillUserProcesses=yes` stops a `session-N.scope` at logout. The container here has no systemd, so this isn't shown.
- **Steps to show it, on a machine with systemd:**
  1. In a terminal, start spyc with one tab running `sleep 1000000`, then `^d` to detach.
  2. Run `systemd-cgls --user-unit` (or `cat /proc/$(pgrep -n spyc-jar)/cgroup`) and note the unit both jars are in.
  3. Run `systemctl --user show -p OOMPolicy,ManagedOOMMemoryPressure <that unit>`, then close the terminal. Check whether the jars are still running and `spyc attach` reaches the session.
  4. Over SSH: log in, repeat step 1, and note `session-N.scope` in `/proc/<jar pid>/cgroup`. Set `KillUserProcesses=yes` in a drop-in under `/etc/systemd/logind.conf.d/`, restart `systemd-logind`, log out, and log in again. Then check whether the jars survived.
  5. To see the OOM side: run `systemd-run --user --scope -p MemoryMax=200M` around a spyc, start a tab that allocates past that, and see which processes go.

### G3. Only the agent socket is kept fresh (read)

A spyc inside a session jar keeps the environment of the login that started it. After a reattach from a different login or terminal:

- **What spyc itself reads, stale:**
  - `TERM_PROGRAM` and `LC_TERMINAL` force iTerm2's image protocol (`src/terminal.rs:435-439`), so a session started in iTerm2 and reattached from another terminal sends images that terminal can't paint.
  - `TMUX` decides whether titles, notifications and OSC 52 copies are wrapped for tmux (`src/term_title.rs:20`, `src/notifications.rs:54`, `src/clipboard.rs:422`).
  - `COLORTERM` and `STY` set the colour depth once at start (`src/app/bootstrap.rs:80-86`).
  - `WAYLAND_DISPLAY` and `DISPLAY` choose the Linux clipboard tool (`src/clipboard.rs:202`, `540`, `545`).
  - SSH detection (`src/app/view_state.rs:736-740`) is the exception: while a terminal is attached, the attach client's `terminal` key decides it (`src/app/proc.rs:434`; `crates/spyc-jar/src/attach.rs:203-208`).
- **What a new tab inherits, stale:** everything spyc started with except `SSH_AUTH_SOCK`. That includes `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`, `KRB5CCNAME`, `SSH_CONNECTION`, `SSH_TTY`, `XDG_SESSION_TYPE`, `TERM_PROGRAM` and `TMUX`. The G1 run showed a `DISPLAY` given to spyc reaching a jarred program unchanged.
- **Elsewhere:** tmux's default `update-environment` list is `DISPLAY KRB5CCNAME MSYSTEM SSH_ASKPASS SSH_AUTH_SOCK SSH_AGENT_PID SSH_CONNECTION WAYLAND_DISPLAY WINDOWID XAUTHORITY XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE` ([`options-table.c:1356-1363`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/options-table.c#L1356-L1363)). Users still reach for `tmux showenv` ([tmux#2706](https://github.com/tmux/tmux/issues/2706), [tmux#5169](https://github.com/tmux/tmux/issues/5169)), and shpool's maintainer calls updating a running shell's environment from outside "a pretty hard problem" ([shpool#111](https://github.com/shell-pool/shpool/issues/111)).
- **Note:** nobody can change a running program's environment; tmux updates only new panes. The attach client already sends the jar one value of its terminal's (`crates/spyc-jar/src/attach.rs:205-208`), so more could go the same way.

### G4. On Linux, a jar inherits spyc's descriptors and hands them to its program (read)

- **spyc to jar:**
  - On macOS a jar gets standard input (its start, a file), output and error (`/dev/null`), and nothing else (`crates/spyc-jar/src/spawn.rs:180-232`).
  - On Linux it is std's `Command` (`crates/spyc-jar/src/spawn.rs:284-295`), which keeps every descriptor not marked close-on-exec. Those are:
    - descriptors spyc itself inherited from whatever started it;
    - a file a Lua script holds open with `io.open` (Lua's `fopen` sets no close-on-exec);
    - a portable-pty pair in the moment before portable-pty marks it, which applies only with jars off or for an overlay (#1844).
- **What the jar keeps:** all of them, for its life. Nothing in `crates/spyc-jar` closes a descriptor it doesn't know. The crate forbids `unsafe`, and a descriptor can be made from a number only with `unsafe` (`crates/spyc-jar/src/lock.rs:146-148`). An upgrade's `exec` keeps them too ("a descriptor that crossed an earlier `exec` … crosses every one", `lock.rs:141-142`).
- **Jar to program:** the jar starts `pty-child` with `Command` (`crates/spyc-jar/src/pty.rs:57-70`), which `exec`s the program without closing anything (`:154-169`). So the program, and everything it starts, holds them as well.
- **Elsewhere:** shpool's shells inherit its PTY descriptors ([shpool#369](https://github.com/shell-pool/shpool/issues/369), open). dtach marks its listening socket close-on-exec ([`master.c:614`](https://github.com/crigler/dtach/blob/b027c27b2439081064d07a86883c8e0b20a183c9/master.c#L614)).
- **Test:** none found that reads a jar's or a program's descriptor table on Linux.
- **Suggested fix:** start a jar on Linux with only its standard streams, as on macOS. A jar already running keeps what it was given.
- **Ruling:** not clause 1 of the release rule. The fix is in spyc, and a jar keeps the strays only until its program ends. It is its own issue, for 3.0.0 final.

### G5. A home shared between machines (shown in #1848)

- **spyc:** session tokens are kept in the state directory under `$HOME` (`src/pane/jar/place.rs:128-132`), while sockets and lock files live in each machine's runtime directory. On machine B, a spyc's first jar start runs a sweep (`src/pane/jar/mod.rs:1007-1016`). For each session token, `sweep_session_tokens` (`src/pane/jar/place.rs:458-472`) asks `gone_on_evidence` (`src/pane/jar/session.rs:312-331`). B's runtime directory has no lock file for A's session, so the lock's state is unknown (`crates/spyc-jar/src/lock.rs:53-56`), and there's no socket either. The newest saved session of that name, also under `$HOME`, names A's spyc by its pid. That pid isn't running on B (`src/state/sessions/manifest.rs:280-296`), so the session reads as gone, and B deletes A's token.
- **Effects (shown in #1848, at `b7aac2e27`):**
  - `spyc attach` on machine A then has no token for a session that is still running.
  - The same check tells a spyc on B that A's spyc isn't running, so a `spyc -r` on B restores A's session and starts its programs a second time, on the same files if the projects are shared too.
  - Also seen in #1848: B's `-r` rewrites A's saved session with B's pid and overwrites the token of A's tab jar. By reading, the second start doesn't need the token loss: `Manifest::running()` and `jar::held` (`src/pane/jar/mod.rs:145-155`) judge only the local process table and runtime directory.
- **Elsewhere:** tmux's maintainer says never to share a socket across machines ([tmux#2771](https://github.com/tmux/tmux/issues/2771)). abduco puts the host name in its socket names ([`abduco.c:374-380`](https://github.com/martanne/abduco/blob/8c32909a159aaa9484c82b71f05b7a73321eb491/abduco.c#L374-L380)). Linux has a boot id spyc already reads (`src/proc_group/boot.rs`); macOS has none yet.
- **Steps to show it again:** two Linux machines sharing `$HOME` (NFS), or two containers on one home volume. On A, start spyc with a tab and `^d`; note the name and `ls ~/.local/state/spyc/jar-tokens/`. On B, start spyc with one tab, then list the directory again. On A, run `spyc attach NAME`. On B, run `spyc -r` and see whether it offers A's session.

### G6. macOS 27: quitting the terminal app may end its jars (not shown on 27; on 26.7.3, shown not to)

- **Elsewhere:** [tmux#5465](https://github.com/tmux/tmux/issues/5465). On macOS 27, quitting Terminal.app with Command-Q sent `SIGTERM` to a detached tmux server. The reporter's log shows `loginwindow` "killing coalition pid" for the server. A process stays in the coalition it was started in through `setsid`, `fork` and `posix_spawn`. The reporter says screen behaves the same. Their way out: `sudo sfltool resetbtm`, then allow the terminal app under background app activity in Login Items.
- **spyc:** a jar starts from spyc, inside the terminal app's coalition, and has no `SIGTERM` handler: nothing in `crates/spyc-jar/src` catches it. If macOS 27 does this to every app, quitting the terminal ends every jar and its program.
- **Shown on macOS 26.7.3 (25G342), by hand:** quitting iTerm, and quitting Terminal.app, each with spyc running `bash` running `htop`, left the jar, `bash` and `htop` alive under `launchd`. spyc ended with the app. macOS 27 is still not shown.
- **The quick check on macOS 27:** start tmux, detach from it, quit the terminal app, then run `pgrep tmux` from another terminal app or over SSH. If tmux is gone, the report holds there and spyc's jars need the full check under "Checks by hand", N1.
- **Sorting:** not an rc.1 blocker; to be answered before 3.0.0 final.
- **Also from this check:** with spyc gone and its tab's jar alive, `spyc attach` finds no session jar, since spyc itself wasn't in one. It should say that `spyc -r` restores the session. That is a 3.0.x issue of its own.

### G7. A service manager's variables reach every jarred program (shown)

- **Shown:** with `NOTIFY_SOCKET`, `INVOCATION_ID`, `LISTEN_FDS=1` and `LISTEN_PID=1` in spyc's environment, the jarred program saw all four, unchanged.
- **Why it matters:** a program that speaks the systemd protocol believes it was socket-activated or should notify a manager. podman was confused by exactly this ([tmux#4035](https://github.com/tmux/tmux/issues/4035)). With `LISTEN_FDS` set, descriptor 3 may also be real, and on Linux it reaches the program too (G4).
- **Elsewhere:** tmux removes them when built with systemd ([`CHANGES:883`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L883)).

### G8 to G13. Smaller gaps from the trackers (read unless noted)

| # | Gap | Seen elsewhere | spyc at `e082fc408` | Status |
|---|---|---|---|---|
| G8 | A terminal's late reply to a query is typed into a pane after a reattach | [tmux#5616](https://github.com/tmux/tmux/issues/5616): a device-attributes reply came seven seconds after a wake and landed as input | spyc probes the terminal at every reattach (`src/terminal.rs:601-620`). Keys typed before an attach are dropped (`crates/spyc-jar/src/attach.rs:88-90`), but a reply later than the probe's wait isn't | Not shown |
| G9 | A program's query to the terminal goes unanswered while nobody owns its tab | [shpool#279](https://github.com/shell-pool/shpool/issues/279): fish stalled two to ten seconds after a reattach | Only an owner answers a program's queries (`docs/JAR_PROTOCOL.md:557`) | Not shown |
| G10 | `^\\` doesn't detach from a terminal using the kitty keyboard protocol | [shpool#71](https://github.com/shell-pool/shpool/issues/71) | The client detaches only on the raw byte (`crates/spyc-jar/src/attach.rs:67`, `369`). spyc pushes keyboard flags onto the attached terminal, which then sends `^\\` as an escape sequence. `^d` inside spyc still detaches | Read, not shown |
| G11 | An attach from a terminal reporting 0×0 | [shpool#445](https://github.com/shell-pool/shpool/issues/445): a 0×0 attach panicked the session for good | The client sends the size it reads (`crates/spyc-jar/src/attach.rs:121-123`, `214`), and the jar applies it unchecked (`crates/spyc-jar/src/jar/conn.rs:329-354`). What the session's spyc then does is unchecked | Read, not shown |
| G12 | Without `XDG_RUNTIME_DIR` or `TMPDIR` (`su`, cron, some containers), another user can make `/tmp/spyc-<uid>` first | [tmux#3216](https://github.com/tmux/tmux/issues/3216) | spyc refuses that directory and says why (`src/pane/jar/place.rs:175-177`, `192-217`), so no tab can start in a jar. Safe, but nothing else works | Read |
| G13 | The SSH agent links aren't kept fresh | (follows A1) | The links live in the runtime directory (`src/pane/ssh_agent.rs:24-31`), which is `$TMPDIR` on macOS. Only an attach points them again, and nothing freshens them as the jar freshens its own files | Not shown |

Also seen, and judged not worth a row: a `spyc-jar attach` run by hand puts the terminal back on a panic but has no `SIGTERM` handler (`spyc attach` has one, `src/terminal.rs`). The attach client exits 0 whatever the program's exit code (`crates/spyc-jar/src/attach.rs:244-246`), as dtach's does. A Linux session keyring revoked at SSH logout ([tmux#5706](https://github.com/tmux/tmux/issues/5706)) would break a tab that uses it.

## C. Open questions

| # | Question | Answer | Status |
|---|---|---|---|
| N1 | Does a jar survive a macOS GUI logout? And quitting the terminal app (G6)? | Quitting the terminal app on macOS 26.7.3: yes, the jar and its programs live on (G6). Logout, and macOS 27: steps in "Checks by hand" | Shown for quitting on 26.7.3; logout and macOS 27 not shown |
| N2 | Can a local spyc lose its lease when the lid closes? | Both sides time the lease with `Instant` (`crates/spyc-jar/src/jar/conn.rs:124-155`). If spyc misses the deadline, the tab reads `[detached]` (`src/pane/jar/link.rs:351-366`, `405-424`), its program runs on, and `^a R` takes it back. Nothing is lost. Whether a sleep can cause it needs the Mac | Read; the sleep is not shown |
| N3 | Shared home: does a spyc on B start A's programs again? | Yes, and worse: B forgets A's token. G5, #1848 | Shown in #1848 |
| N4 | `sudo spyc`, or `su` keeping the first user's `XDG_RUNTIME_DIR` | The check refuses with "belongs to uid N, not this user's M; no jar is trusted there" (`src/pane/jar/place.rs:202-208`): it says what's wrong, not what to do. A root spyc with the user's `HOME` would write root-owned files in the user's state directory, as a pre-3.0 spyc would | Read; not shown |
| N5 | A jar's core dump holds its scrollback and its token | No `setrlimit`, `RLIMIT_CORE` or `PR_SET_DUMPABLE` in `crates/spyc-jar/src` | Read |
| N6 | Does `spyc attach` leave the terminal non-blocking? (tmux fixed "`tmux ls && cat`", [`CHANGES:2840`](https://github.com/tmux/tmux/blob/ad13dba9dc5854290fb84954c37d01bd35a31312/CHANGES#L2840)) | The client only sets and restores the terminal's modes (`crates/spyc-jar/src/attach.rs:79-110`); nothing in it sets `O_NONBLOCK` | Read; the run was inconclusive |
| N7 | macOS's default limit is 256 descriptors; a handover carries 200 connections | A handover's limit is one `SCM_RIGHTS` message (`crates/spyc-jar/src/handover.rs:29-31`). A jar out of descriptors queues a connection rather than dropping it, and an upgrade short of descriptors answers busy | Read; tests `tests/jar_process/room.rs:21`, `tests/jar_process/answers.rs:230`, `:255`, `:307`, `tests/jar_process/upgrade_states.rs:155` |
| N8 | Do a service manager's variables reach programs? | Yes: G7 | Shown |
| N9 | Is a tab jar's socket path bounded the way a session's is? | No. It is the socket directory plus 21 bytes (`src/pane/jar/place.rs:81-92`), unchecked. A long `XDG_RUNTIME_DIR` or `TMPDIR` fails at the jar's `bind` (`crates/spyc-jar/src/cli.rs:211-212`), and the tab doesn't start | Read; not shown |
| N10 | A full disk while the jar writes its record, or spyc its token or a store copy | The record is written as best it can be and bounded (`crates/spyc-jar/src/record.rs`). A token that can't be saved stops the jar before it starts (`src/pane/jar/mod.rs:707-708`) | Read in part; not shown |

## Checks by hand on macOS

These need a Mac and a person at it.

**G6, the quick check on macOS 27.** Start tmux, detach from it, quit the terminal app, then run `pgrep tmux` from another terminal app or over SSH. If tmux lives on, the report doesn't hold on that Mac. If it is gone, do the full check below.

**N1 and G6, logout and quitting the terminal.** On macOS 26.7.3, quitting was checked: the jar and its programs lived on (G6). Use a scratch project and a program that writes a heartbeat:

1. In Terminal.app, start spyc with one tab running `sh -c 'while :; do date >> /tmp/jar-heartbeat; sleep 5; done'`. Note `pgrep -l spyc-jar`.
2. Quit Terminal.app with Command-Q. From another terminal app, or over SSH from another machine, run `pgrep -l spyc-jar` and `tail -2 /tmp/jar-heartbeat`. Then `spyc -r` or `spyc attach` to see whether the tab is the same program.
3. Repeat with `^d` first, so spyc runs in its own jar, then quit the app.
4. Repeat steps 1 and 3, but log out of macOS instead of quitting, log in again, and check the heartbeat's last time against the logout's.
5. Note the macOS version (`sw_vers`) and whether the terminal app is listed under Login Items, "Allow in the Background".

**N2, the lid.** Start spyc with a heartbeat tab as above and `^d`; then `spyc attach`. Close the lid for five minutes, open it, and see whether the tab reads `[detached]` and whether the heartbeat has a gap. Repeat with spyc not detached.

## Rust crates worth reading

For lessons, not as dependencies. These come from the first survey and were not re-checked.

| Crate | Why |
|---|---|
| `shpool` (`libshpool`, `shpool-protocol`) | The closest relative: Rust, one daemon keeping shells alive |
| `ecdysis`, `shellflip` | Replacing a running process by handing it sockets and state, to compare with the jar's handover |
| `process-wrap` | Process groups, sessions and kill semantics across platforms |
| `pueue` | A daemon and client that manage child process groups and persist state |
| `zellij` (server), wezterm's mux and `codec` | Session persistence and versioned messages |
| `listenfd` | Socket activation, if G2 leads to a systemd unit |

## Sources

- [tmux](https://github.com/tmux/tmux), [abduco](https://github.com/martanne/abduco), [shpool](https://github.com/shell-pool/shpool), [dtach](https://github.com/crigler/dtach), [GNU screen manual](https://www.gnu.org/software/screen/manual/)
- [systemd kills gnome-shell or gnome-terminal if gnome-terminal uses much memory (Launchpad 1985887)](https://bugs.launchpad.net/bugs/1985887)
- [When out of memory killer kills a child, gnome-terminal also dies (Red Hat 1796828)](https://bugzilla.redhat.com/show_bug.cgi?id=1796828)
- [KillUserProcesses by default (Fedora change page)](https://www.fedoraproject.org/wiki/Changes/KillUserProcesses_by_default)
