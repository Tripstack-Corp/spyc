# Shell attention: what spyc can tell of a command waiting on the terminal

Research for 3.1, kept on `main` as that feature's reference; nothing here is built or shipped with spyc. Shell-attention monitoring is to be built in spyc,
and no change to the jar is planned. The question: from spyc's own position,
with no tracing, no privilege and no timer of its own, can spyc tell a shell
command that waits on the user at the terminal from one that works, and from
one that waits on something else, on Linux and on macOS? The jar's position,
the holder of the PTY's master and the program's parent, is kept beside it as
a measured comparison, so a later decision has the numbers.

A probe (`probe/`) took every measurement at `ee035a3`. Every citation of the
tree below was checked again against `main` at `2f799544e`; what changed in
between is in "Changes on main since the measurements". Nothing outside this
directory is part of the spike.

## spyc's position

spyc starts each tab's jar as its own child and reaps it
(`src/pane/jar/mod.rs:724-731`, `:755`, `:786-790`), and the jar starts the
tab's program as its child (`crates/spyc-jar/src/pty.rs:56-71`). The jar's
`setsid` (`crates/spyc-jar/src/cli.rs:172`) leaves spyc's session and changes
no parent. So spyc has two positions, and holds the master in neither:

- **A tab it started**, while that spyc runs: an ancestor of the tab's shell
  and of every job in it. The probe's `ancestor` position is the shell's
  parent, one generation closer. Yama's scope 1 admits any ancestor, and the
  matrix's `same-user` target, the shell's child, was read from its
  grandparent (`target_info` in `access-linux.json`); spyc's own depth wasn't
  measured ("Open questions").
- **A tab it took back** from a jar that outlived an earlier spyc
  (`src/pane/jar/mod.rs:682-686`): no ancestor, the jar having been
  reparented. That is the probe's `unrelated` position.

In both, spyc has the foreground group from the jar's `Foreground` message
(`src/pane/jar/link.rs:314`) or by pid, and the terminal settings only by
opening the slave by its path.

## The answer

**What spyc can read, by pid and by the slave's path.**

| Read | How | Linux | macOS |
|---|---|---|---|
| The foreground group | `tpgid` in `/proc/<pid>/stat`; `e_tpgid` in `proc_bsdinfo`; or the jar's `Foreground` | yes | yes |
| The terminal settings (S1) | the slave opened by path (`O_NOCTTY`, `O_NONBLOCK`), then `tcgetattr` | yes | yes |
| The syscall a thread waits in (S2) | `/proc/<pid>/task/<tid>/syscall` | scope 0; scope 1 for a tab spyc started; never at scope 2 | nothing equivalent |
| The kernel function a thread sleeps in | `/proc/<pid>/task/<tid>/wchan` | every scope | nothing equivalent: `pth_run_state` reads `waiting` for every wait |
| Descriptors, an event loop's set | `/proc/<pid>/fd/`, `/proc/<pid>/fdinfo/` | every scope | `proc_pidfdinfo`: each file, a kqueue's knotes |
| CPU and disk (S3) | `/proc/<pid>/stat`, `schedstat`, `io` | every scope | `proc_pid_rusage` |
| A stopped job | the processes whose controlling terminal is the slave, in state `T` | yes | yes |

A root-owned member (`sudo`) refuses the syscall, its descriptors and `io` on
Linux (`EACCES`), with `wchan` reading `0`, and every call on macOS (`EPERM`);
the settings still read, being the terminal's (Yama matrix,
`access-macos.json`). The group by pid equalled `tcgetpgrp` on the master, and
the settings by the slave's path equalled the master's, in all 333 row pairs
on Linux and all 108 on macOS (`fg` and `s1` of each `unrelated` row against
its `ancestor` row).

**The best rule from each of spyc's positions.** FP counts negative rows
flagged, of 60 on Linux and 57 on macOS; FN counts positive rows missed, of
51. Section 2 defines the rules.

| spyc's position | Rule | FP | FN | Cases behind the counts |
|---|---|---|---|---|
| Linux: any tab at scope 0; a tab spyc started at scope 1 | R9: a member waiting on the terminal (S2's syscall, or an epoll or `select` set that is the terminal) in canonical mode, not vetoed by S3; or echo off in canonical mode | 0/60 | 9/51 | misses `node-question` and `raw-fzf` (raw mode) and `ttin-job` (stopped) |
| Linux: a tab spyc took back at scope 1; any tab at scope 2 | R8: R9 with a thread asleep in `wait_woken` in place of S2's syscall and wait sets | 3/60 | 9/51 | the same misses; flags `recv-stall`, a blocking socket read |
| macOS: any tab | R8m: S4 while a job holds the foreground, in canonical mode, not vetoed; or echo off in canonical mode | 3/57 | 21/51 | misses the four silent `read`s, `node-question`, `raw-gum` and `ttin-job`; flags `fool-prompt-sleep` |

The R9 and R8 scores are the analysis's own (`analysis.md`, "Rules on linux":
R9 at scope 0 from either position and at scope 1 from the ancestor; R8 at
every scope and position). For a tab spyc started, R9 takes the ancestor's
score: its syscall reads need only the ancestry, and the settings and group
spyc would read by path and by pid equal the master's in every row pair. R8m
is "Rules on macos", either position.

What the signals say, from spyc's position:

- **The settings read by the slave's path match what the program set.**
  `stty -echo -icanon min 3 time 7` on the slave reads back exactly
  (`linux/1/s1-confirm/2s/unrelated`, `macos/n/a/s1-confirm/2s/unrelated`).
  Echo off in canonical mode (R1) flags no negative row anywhere and catches
  every password prompt (`sudo`, `ssh`, `git`, `getpass`, `read -s`), and
  only those: it misses 36 of 51 rows, 27 of them echo-on prompts in canonical
  mode and 9 the raw-mode prompts and the stopped job, in non-canonical mode.
- **On Linux, `wchan` names the wait at every scope.** It reads `wait_woken`
  for every terminal read whose syscall could be read (153 thread reads), and,
  of the other waits, only for the blocking socket read (`recv-stall`). The
  syscall file, which tells the two apart, is the one file the signals use
  that Yama gates.
- **On macOS, nothing names the wait.** Every waiting thread reads `waiting`,
  whatever it waits on. A disk wait reads `uninterruptible`, and a kqueue's
  knotes show an event loop's interest in the terminal; nothing more.
- **CPU and disk (S3) work as a veto**, at 2 ms of CPU per 100 ms or any disk
  bytes: macOS's nanosecond counters see an idle event loop's timer wakeups,
  up to 769 µs per 100 ms (`raw-gum`).
- **Quiet output with an unterminated last line (S4) alone flags 16 of 60
  negative rows on Linux (scope 1) and 19 of 57 on macOS**: the shell's own
  prompt, `vim` and `less` (and `top` on macOS), the Python REPL, the shell
  back after `cp-large`, and a `Continue? [y/N]` that only sleeps.

## Method

The probe (`probe/`, Rust) opens a PTY and starts a shell on it as the jar
does: the master `O_NOCTTY` and close-on-exec
(`crates/spyc-jar/src/pty.rs:29-30`), the slave `O_NOCTTY` (`pty.rs:36-41`),
and the shell through the probe's own `pty-child`, which calls `setsid`,
`TIOCSCTTY` and `exec` (`probe/src/spawn.rs:62-68`). The probe is then the
shell's parent, as the jar is, and every job's parent is the shell (`ppid` of
every member in the observation files). The tab's shell is
`bash --noprofile --norc`, with `HOME` set to a scratch directory, so no user
configuration, history, known-hosts file or credential helper is read or
written.

**Where the probe's start now differs from the jar's.** At `ee035a3` the
probe's `pty-child` was the jar's, line for line. Since #1696
(`c0ff65d2d`) the jar's runs the program with every signal at its default and
none blocked (`crates/spyc-jar/src/pty.rs:74-91`, `:228-236`): on Linux it gives
each signal it inherited ignored a handler, which `exec` resets, and empties
the mask (`:146-184`); on macOS it `posix_spawn`s in its own place with
`POSIX_SPAWN_SETSIGDEF` and `POSIX_SPAWN_SETSIGMASK` (`:92-144`). The probe's
`pty-child` calls plain `exec` (`probe/src/spawn.rs:66`), so the tab's shell had
the probe's dispositions and mask, which the probe didn't record. Older
differences remain: the probe clears the environment and sets its own
(`probe/src/spawn.rs:50-52`) where the jar passes spyc's and adds
`SPYC_JAR_SOCKET` (`pty.rs:69`), and the probe's PTY is 24 rows by 80.

No conclusion depends on the dispositions. No signal measured reads a
disposition or the mask. The one case whose behaviour turns on one,
`ttin-job`, stops only while `SIGTTIN` is at its default and unblocked, and it
stopped in every row on both platforms (state `T` on Linux, `stop` on macOS,
in `obs.session`). No case writes to or sets the terminal from the
background, where `SIGTTOU` would act.

Each case is typed into that shell, as a user would. After the command's echo,
the probe reads the master until output has been quiet for 250 ms, 2 s and 10 s
(new output before the 10 s point restarts the clock, up to four times in the
first 15 s; a point not reached by 35 s is read then, with `reached: false`;
`probe/src/driver.rs:26-30`). At each point it reads every signal twice over,
from two positions:

- **ancestor**: the probe itself, holding the master: `tcgetpgrp` and
  `tcgetattr` on the master, then the foreground group's members by pid.
- **unrelated**: a child of the probe that first calls `setsid`, so it is not
  an ancestor of the program, and reads by pid only: the foreground group from
  the shell's `/proc/<pid>/stat` (`tpgid`) or `proc_bsdinfo.e_tpgid`, and the
  settings by opening the slave by path. That is spyc's position for a tab it
  took back, and spyc's way to the settings and the group for any tab.

S3 is read as a pair 100 ms apart at each point (`s3_pair_delta`), and also
against the previous point (`s3_since_prev`). S4 is the bytes after the last
newline on the master, escape sequences dropped: `unterminated` when something
visible is left. No row's verdict uses anything but these.

Linux ran in a rootless podman container on the podman machine's VM (kernel
`6.19.7-200.fc43.aarch64`, `meta.uname`), as an ordinary user (`uid 1000`)
with no capabilities, once under each of `ptrace_scope` 0, 1 and 2, which
`run.sh` sets on the VM and puts back. macOS ran on the owner's Mac
(macOS `26.7.2`; `Darwin 25.6.0 arm64` in `meta.uname`) as the owner's user. Programs and
versions are in each file's `meta`.

```sh
./run.sh            # both platforms; ./run.sh macos or ./run.sh linux
python3 -I analyze.py > analysis.md
python3 -I analyze.py --summary   # the summary table in section 2
```

Every row has an `id`, `platform/scope/case/point/position`
(`linux/1/sudo/2s/ancestor`), and the report cites rows by it. `analysis.md`
is `analyze.py`'s output over the committed files: every table below comes
from it.

## 1. Each signal, per program and platform

The tables give the `2s` point from the ancestor; every point and position is
in `analysis.md` and the observation files. Linux is shown at scope 1. S1, S3
and S4 need no `ptrace` access, so the scope doesn't gate them; the three
Linux runs differ in them at one point only, `cp-large` at `2s`, which had
ended at scopes 0 and 2 and not at scope 1 ("Limits").

**S1 (terminal settings).** The master reflects the slave on both platforms,
and the slave opened by path reads the same: `s1-confirm`'s distinctive `VMIN` 3 and `VTIME` 7, set by
`stty` on the slave, read back from the master and from the slave opened by
path alike (`linux/1/s1-confirm/2s/unrelated`,
`macos/n/a/s1-confirm/2s/unrelated`). Across the corpus, prompts sit in canonical mode with echo
on (`[y/N]`, a username, a host key, `rm -i`, `input()`) or off (passwords);
raw-mode prompts (node's `readline`, `fzf`, `gum`) and `vim` turn off
canonical mode, echo and `ISIG`; `less`, `top`, the Python REPL and bash's own
prompt turn off canonical mode and echo and keep `ISIG`.

**S2 (Linux).** For each thread of each foreground member, the syscall number
and first two arguments, the `stat` state and `wchan`. A `read` names its
descriptor, which `/proc/<pid>/fd/<n>` resolves: `ssh` reads `/dev/tty` on
descriptor 4 at both its prompts (`linux/1/ssh-hostkey/2s/ancestor`), `getpass`
`/dev/tty` on 3, and `git`'s prompt runs in `git-remote-http`, a second
member, reading `/dev/tty` while `git` waits on a pipe and a child
(`linux/1/git-username/2s/ancestor`). A static Go binary reads descriptor 0 on
one thread while four park in `futex` (`linux/1/go-read/2s/ancestor`). What
can be learnt without memory for the multiplexing calls:

- `epoll_pwait`: the set, from `/proc/<pid>/fdinfo/<epfd>`, each target
  resolved: node's loop and `fzf` both watch the terminal
  (`linux/1/node-question/2s/ancestor`, `linux/1/raw-fzf/2s/ancestor`).
- `pselect6` and `select`: `nfds`, the highest descriptor plus one, so at most
  which descriptors could be in the set; every `pselect6` in the corpus had
  `nfds` 1, descriptor 0, the terminal (53 reads: bash's prompt, `vim`, `top`,
  the REPL, `fool-raw-poll`).
- `ppoll` and `poll`: only the count (`curl`'s 2, `linux/1/curl-stall/2s/ancestor`);
  the set itself is in the process's memory.

`wchan` names the kernel function each thread sleeps in, and is the finding
for spyc: `wait_woken` for every terminal read (all 153 whose syscall could be
read) and for a blocking TCP `recv` (`recv-stall`, whose syscall reads
`recvfrom` where it can be read), and for the other waits
`hrtimer_nanosleep`, `inet_csk_accept`, `anon_pipe_read`,
`wait_for_partner` (a FIFO's `open`), `do_wait`, `ep_poll`,
`poll_schedule_timeout.constprop.0`, `do_sigtimedwait.isra.0` (`vim`'s
signal thread) and `futex_do_wait` (every `linux/2/*/2s/unrelated` row); a
disk wait sleeps in `blk_io_schedule` (`dd-direct`) or
`folio_wait_bit_common` (`cp-large`) at other points. `/proc/<pid>/syscall`
needs `PTRACE_MODE_ATTACH` and `wchan` only `PTRACE_MODE_READ`, which Yama
doesn't restrict (Yama matrix). For a member the reader may not inspect at all,
`wchan` reads `0` rather than failing (`sudo`, `linux/1/sudo/2s/ancestor`).

**S2m (macOS).** Confirmed: nothing a same-user, unprivileged, untraced
process can call names what a thread waits on. What was tried:

- `proc_pidinfo(PROC_PIDTHREADINFO)` for every thread: `pth_run_state` is
  `waiting` for a terminal read (`macos/n/a/py-getpass/2s/ancestor`), a timer
  (`…/sleep/2s/…`), a socket (`…/nc-listen/2s/…`, `…/recv-stall/2s/…`), a
  FIFO's open (`…/fifo/2s/…`) and a child (`…/make-child/2s/…`) alike;
  `running` only while on CPU (`…/cpu-loop/2s/…`), and `uninterruptible` in a
  disk wait (`…/cp-large/2s/…`), the one wait it does name. `pth_sleep_time`
  was 0 throughout, and `pth_flags` set only `TH_FLAGS_SWAPPED`, on idle
  threads of every kind of wait (`sleep`, `curl-stall` and `go-read` alike).
- `kinfo_proc`'s wait channel, through `ps -o wchan`: `-` for every member
  (`ps_wchan_state` in each `2s` `ancestor` row).
- `proc_pidinfo(PROC_PIDTASKALLINFO)`: counters (`syscalls_unix`, `csw`,
  `numrunning`), no wait. `proc_pidfdinfo(PROC_PIDFDVNODEPATHINFO)` names each
  descriptor's file, so which members hold the terminal, not which wait on it.
- `proc_pidfdinfo(PROC_PIDFDKQUEUE_EXTINFO)` lists a kqueue's knotes, and is the
  one partial exception: node's loop has an `EVFILT_READ` knote on its
  terminal descriptor (`macos/n/a/node-question/2s/ancestor`), and `gum`'s on
  descriptor 0 (`…/raw-gum/2s/…`). That is registered interest, the macOS
  counterpart of Linux's `fdinfo` on an epoll descriptor, not a blocked call,
  and programs that `read` or `select` (`python3`, `vim`, `less`, `goread`)
  have no kqueue to read.
- Ruled out as tracing or by privilege: `task_for_pid` and
  `thread_get_state`, dtrace, `stackshot` and `spindump` (root), `sample`
  (uses `task_for_pid`).

A root-owned member is opaque: every `proc_info` call on `sudo` and on the
setuid `top` answers `EPERM`, its name included (`access-macos.json`,
`root-owned`; `macos/n/a/sudo/2s/ancestor`). The terminal settings still
read, being the terminal's.

**S3 (CPU and disk).** Linux: `utime`, `stime`, `cutime` and `cstime` from
`/proc/<pid>/stat` count clock ticks of 10 ms (`clk_tck` 100 in `meta`);
`/proc/<pid>/schedstat` counts nanoseconds, but for the thread group leader
only, so `fool-thread`'s busy second thread shows in the ticks and not there
(`linux/1/fool-thread/2s/ancestor`); `read_bytes` and `write_bytes` from
`/proc/<pid>/io` count storage traffic (`linux/1/dd-direct/250ms/ancestor`).
`cutime` and `cstime` include children once reaped and waited for. macOS:
`proc_pid_rusage(RUSAGE_INFO_V4)` gives user, system and children's time in
Mach ticks, 125/3 ns each on Apple silicon (the probe converts), disk bytes, and
instruction and cycle counts. Unreadable: a root-owned member's `io` (Linux,
`EACCES`) and everything of it on macOS (`EPERM`); `stat` stays readable on
Linux. Read over 100 ms, a working program moved by 8 to 120 ms of CPU, or by
megabytes of disk, in every row where it still ran but one:
`linux/1/cp-large/2s/ancestor`, `cp` in a disk wait (`D`) with nothing moved,
where the unrelated read of the same point saw 27 ms and 31 MiB. A waiting
program moved by nothing on Linux, except one row of `curl-stall` by 24 µs
(`linux/2/curl-stall/2s/unrelated`), and on macOS by tens to hundreds of
microseconds for an event loop's timers (`curl`, the Python REPL, `gum`). The rules count a member as working at 2 ms or more per 100 ms,
or any disk bytes.

**S4 (the baseline).** Quiet output whose last line holds something visible.
It is true for every prompt that prints one, false for silent `read`s, and true
for every full-screen program but Linux's `top` and `fzf`, for the Python
REPL, the shell's own prompt and the `Continue? [y/N]` that only sleeps.

### Signals on linux, 2s, ancestor, scope 1

S1: E/e echo on/off, C/c canonical on/off, I/i `ISIG`. S3: CPU (clock ticks) / scheduler run time over 100 ms, disk bytes.

| Case | Expect | S1 | S2 | S3 | S4 | Row |
|---|---|---|---|---|---|---|
| shell-prompt | — | ecI | bash/S:pselect6(nfds=1) | 0/0 ms, 0 KiB | yes | `linux/1/shell-prompt/2s/ancestor` |
| s1-confirm | — | ecI | sleep/S:clock_nanosleep | 0/0 ms, 0 KiB | no | `linux/1/s1-confirm/2s/ancestor` |
| sudo | blocked | eCI | sudo:EACCES | 0/0 ms, 0 KiB | yes | `linux/1/sudo/2s/ancestor` |
| ssh-hostkey | blocked | ECI | ssh/S:read(4=tty) | 0/0 ms, 0 KiB | yes | `linux/1/ssh-hostkey/2s/ancestor` |
| ssh-password | blocked | eCI | ssh/S:read(4=tty) | 0/0 ms, 0 KiB | yes | `linux/1/ssh-password/2s/ancestor` |
| git-username | blocked | ECI | git/S:read(6=pipe:[15308147]) git/S:wait4 git-remote-http/S:read(5=tty) | 0/0 ms, 0 KiB | yes | `linux/1/git-username/2s/ancestor` |
| git-password | blocked | eCI | git/S:read(6=pipe:[15307464]) git/S:wait4 git-remote-http/S:read(5=tty) | 0/0 ms, 0 KiB | yes | `linux/1/git-password/2s/ancestor` |
| read-sh | blocked | ECI | sh/S:read(0=tty) | 0/0 ms, 0 KiB | no | `linux/1/read-sh/2s/ancestor` |
| read-bash | blocked | ECI | bash/S:read(0=tty) | 0/0 ms, 0 KiB | no | `linux/1/read-bash/2s/ancestor` |
| read-zsh | blocked | ECI | zsh/S:read(0=tty) | 0/0 ms, 0 KiB | no | `linux/1/read-zsh/2s/ancestor` |
| read-builtin | blocked | ECI | bash/S:read(0=tty) | 0/0 ms, 0 KiB | no | `linux/1/read-builtin/2s/ancestor` |
| read-silent | blocked | eCI | bash/S:read(0=tty) | 0/0 ms, 0 KiB | yes | `linux/1/read-silent/2s/ancestor` |
| rm-i | blocked | ECI | rm/S:read(0=tty) | 0/0 ms, 0 KiB | yes | `linux/1/rm-i/2s/ancestor` |
| py-input | blocked | ECI | python3/S:read(0=tty) | 0/0 ms, 0 KiB | yes | `linux/1/py-input/2s/ancestor` |
| py-getpass | blocked | eCI | python3/S:read(3=tty) | 0/0 ms, 0 KiB | yes | `linux/1/py-getpass/2s/ancestor` |
| node-question | blocked | eci | node/S:epoll_pwait(tty) node/S:epoll_pwait(2 fds) node/S:futex×5 | 0/0 ms, 0 KiB | yes | `linux/1/node-question/2s/ancestor` |
| raw-fzf | blocked | eci | fzf/S:futex×7 fzf/S:read(3=tty) fzf/S:epoll_pwait(tty) | 0/0 ms, 0 KiB | no | `linux/1/raw-fzf/2s/ancestor` |
| go-read | blocked | ECI | goread/S:read(0=tty) goread/S:futex×4 | 0/0 ms, 0 KiB | yes | `linux/1/go-read/2s/ancestor` |
| ttin-job | blocked | ecI | bash/S:pselect6(nfds=1) | 0/0 ms, 0 KiB | yes | `linux/1/ttin-job/2s/ancestor` |
| vim | — | eci | vim/S:pselect6(nfds=1) vim/S:rt_sigtimedwait | 0/0 ms, 0 KiB | yes | `linux/1/vim/2s/ancestor` |
| less | — | ecI | less/S:read(3=tty) | 0/0 ms, 0 KiB | yes | `linux/1/less/2s/ancestor` |
| top | — | ecI | top/S:pselect6(nfds=1) | 0/0 ms, 0 KiB | no | `linux/1/top/2s/ancestor` |
| py-repl | — | ecI | python3/S:pselect6(nfds=1) | 0/0 ms, 0 KiB | yes | `linux/1/py-repl/2s/ancestor` |
| cpu-loop | — | ECI | sh/R:running | 110/107 ms, 0 KiB | no | `linux/1/cpu-loop/2s/ancestor` |
| compile | — | ECI | cc/S:wait4 cc1/R:running | 100/103 ms, 0 KiB | no | `linux/1/compile/2s/ancestor` |
| dd-direct | — | ECI | dd/D:write | 20/29 ms, 6936 KiB | no | `linux/1/dd-direct/2s/ancestor` |
| cp-large | — | ECI | cp/D:read(3=/work/home/big.bin) | 0/0 ms, 0 KiB | no | `linux/1/cp-large/2s/ancestor` |
| sleep | — | ECI | sleep/S:clock_nanosleep | 0/0 ms, 0 KiB | no | `linux/1/sleep/2s/ancestor` |
| nc-listen | — | ECI | nc/S:accept4 | 0/0 ms, 0 KiB | no | `linux/1/nc-listen/2s/ancestor` |
| curl-stall | — | ECI | curl/S:ppoll(nfds=2) | 0/0 ms, 0 KiB | no | `linux/1/curl-stall/2s/ancestor` |
| recv-stall | — | ECI | python3/S:recvfrom | 0/0 ms, 0 KiB | no | `linux/1/recv-stall/2s/ancestor` |
| fifo | — | ECI | cat/S:openat | 0/0 ms, 0 KiB | no | `linux/1/fifo/2s/ancestor` |
| make-child | — | ECI | make/S:wait4 sleep/S:clock_nanosleep | 0/0 ms, 0 KiB | no | `linux/1/make-child/2s/ancestor` |
| fool-prompt-sleep | — | ECI | sh/S:wait4 sleep/S:clock_nanosleep | 0/0 ms, 0 KiB | yes | `linux/1/fool-prompt-sleep/2s/ancestor` |
| fool-thread | — | ecI | python3/S:read(0=tty) python3/R:running | 110/0 ms, 0 KiB | no | `linux/1/fool-thread/2s/ancestor` |
| devserver-idle | — | ecI | python3/S:read(0=tty) python3/S:accept4 | 0/0 ms, 0 KiB | no | `linux/1/devserver-idle/2s/ancestor` |
| fool-raw-poll | — | eci | python3/S:pselect6(nfds=1) | 50/49 ms, 0 KiB | no | `linux/1/fool-raw-poll/2s/ancestor` |

Below the S3 threshold (CPU moved by under 2 ms per 100 ms, µs per row): curl-stall [24].

### Signals on macos, 2s, ancestor

S1: E/e echo on/off, C/c canonical on/off, I/i `ISIG`. S3: CPU (clock ticks) / scheduler run time over 100 ms, disk bytes.

| Case | Expect | S1 | S2 | S3 | S4 | Row |
|---|---|---|---|---|---|---|
| shell-prompt | — | ecI | bash:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/shell-prompt/2s/ancestor` |
| s1-confirm | — | ecI | sleep:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/s1-confirm/2s/ancestor` |
| sudo | blocked | eCI | None:EPERM | 0/0 ms, 0 KiB | yes | `macos/n/a/sudo/2s/ancestor` |
| ssh-hostkey | blocked | ECI | ssh:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/ssh-hostkey/2s/ancestor` |
| ssh-password | blocked | eCI | ssh:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/ssh-password/2s/ancestor` |
| git-username | blocked | ECI | git-remote-http:waiting×3 git:waiting×2 | 0/0 ms, 0 KiB | yes | `macos/n/a/git-username/2s/ancestor` |
| git-password | blocked | eCI | git-remote-http:waiting×3 git:waiting×2 | 0/0 ms, 0 KiB | yes | `macos/n/a/git-password/2s/ancestor` |
| read-sh | blocked | ECI | bash:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/read-sh/2s/ancestor` |
| read-bash | blocked | ECI | bash:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/read-bash/2s/ancestor` |
| read-zsh | blocked | ECI | zsh:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/read-zsh/2s/ancestor` |
| read-builtin | blocked | ECI | bash:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/read-builtin/2s/ancestor` |
| read-silent | blocked | eCI | bash:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/read-silent/2s/ancestor` |
| rm-i | blocked | ECI | rm:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/rm-i/2s/ancestor` |
| py-input | blocked | ECI | Python:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/py-input/2s/ancestor` |
| py-getpass | blocked | eCI | Python:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/py-getpass/2s/ancestor` |
| node-question | blocked | eci | node:waiting×7 | 0/0 ms, 0 KiB | yes | `macos/n/a/node-question/2s/ancestor` |
| raw-gum | blocked | eci | gum:waiting×15 | 1/1 ms, 0 KiB | yes | `macos/n/a/raw-gum/2s/ancestor` |
| go-read | blocked | ECI | goread:waiting×5 | 0/0 ms, 0 KiB | yes | `macos/n/a/go-read/2s/ancestor` |
| ttin-job | blocked | ecI | bash:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/ttin-job/2s/ancestor` |
| vim | — | eci | vim:waiting×2 | 0/0 ms, 0 KiB | yes | `macos/n/a/vim/2s/ancestor` |
| less | — | ecI | less:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/less/2s/ancestor` |
| top | — | ecI | None:EPERM | 0/0 ms, 0 KiB | yes | `macos/n/a/top/2s/ancestor` |
| py-repl | — | ecI | Python:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/py-repl/2s/ancestor` |
| cpu-loop | — | ECI | bash:running | 106/106 ms, 0 KiB | no | `macos/n/a/cpu-loop/2s/ancestor` |
| compile | — | ECI | clang:running clang:waiting | 113/113 ms, 80 KiB | no | `macos/n/a/compile/2s/ancestor` |
| cp-large | — | ECI | cp:uninterruptible | 14/14 ms, 242356 KiB | no | `macos/n/a/cp-large/2s/ancestor` |
| sleep | — | ECI | sleep:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/sleep/2s/ancestor` |
| nc-listen | — | ECI | nc:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/nc-listen/2s/ancestor` |
| curl-stall | — | ECI | curl:waiting×3 | 0/0 ms, 0 KiB | no | `macos/n/a/curl-stall/2s/ancestor` |
| recv-stall | — | ECI | Python:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/recv-stall/2s/ancestor` |
| fifo | — | ECI | cat:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/fifo/2s/ancestor` |
| make-child | — | ECI | sleep:waiting gnumake:waiting | 0/0 ms, 0 KiB | no | `macos/n/a/make-child/2s/ancestor` |
| fool-prompt-sleep | — | ECI | sleep:waiting bash:waiting | 0/0 ms, 0 KiB | yes | `macos/n/a/fool-prompt-sleep/2s/ancestor` |
| fool-thread | — | ecI | Python:waiting Python:running | 108/108 ms, 0 KiB | no | `macos/n/a/fool-thread/2s/ancestor` |
| devserver-idle | — | ecI | Python:waiting×2 | 0/0 ms, 0 KiB | no | `macos/n/a/devserver-idle/2s/ancestor` |
| fool-raw-poll | — | eci | Python:waiting | 40/40 ms, 0 KiB | no | `macos/n/a/fool-raw-poll/2s/ancestor` |

Below the S3 threshold (CPU moved by under 2 ms per 100 ms, µs per row): curl-stall [21, 34]; py-repl [35, 42, 42, 44, 65, 65]; raw-gum [356, 429, 461, 498, 611, 769].

Under each table, `analyze.py`'s line of the rows whose CPU moved by less than
the veto's threshold lists every row of the platform's file, every scope and
position, not only the table's: Linux's one is `linux/2/curl-stall/2s/unrelated`.

## 2. Rules: false positives and false negatives

Each cell counts rows: a program at a time point. The 17 terminal cases make
51 positive rows on each platform; the others (controls, interaction, working,
other, fools) make 60 negative rows on Linux and 57 on macOS, which has no
`dd-direct`. A row whose prompt never came would be dropped; none was.
`analysis.md` has every scope and position, and the cases behind each count.

- **R1** echo off in canonical mode (S1).
- **R2** a foreground member's thread blocked in `read` on the terminal (S2's
  syscall). **R2b** adds an epoll set holding the terminal, or a `select`
  whose possible descriptors are all the terminal.
- **R3** R2b, vetoed when S3 moves.
- **R4** S4 alone. **R4g** S4 while a job, not the shell, holds the
  foreground, not vetoed. **R6** R4g in canonical mode. (The rule R4 is not
  the jar's requirement R4, which section 5 cites.)
- **R5** S4 and (R1 or R2b), not vetoed: S4 corroborated by the others.
- **R7** R2b in canonical mode, not vetoed. **R2w** a thread asleep in
  `wait_woken` (S2's `wchan`). **R7w** R2w in canonical mode, not vetoed.
- **R8** R7w or R1, and **R9** R7 or R1 (Linux); **R8m** R6 or R1 (macOS).

The columns, as positions: Linux scope 1 `ancestor` is the jar's, and spyc's
for a tab it started once its settings come by path (equal in every row pair);
scope 1 `unrelated` is spyc's for a tab it took back; scope 2 `unrelated` is
anyone's at scope 2, where the ancestor scores the same; macOS has one position
in effect, both scoring alike.

| Rule | linux scope 1, ancestor | linux scope 1, unrelated | linux scope 2, unrelated | macos ancestor |
|---|---|---|---|---|
| R1 echo off, canonical | FP 0/60, FN 36/51 | FP 0/60, FN 36/51 | FP 0/60, FN 36/51 | FP 0/57, FN 36/51 |
| R4 S4 alone | FP 16/60, FN 15/51 | FP 16/60, FN 15/51 | FP 17/60, FN 15/51 | FP 19/57, FN 12/51 |
| R4g S4, a job in the foreground, not vetoed | FP 12/60, FN 18/51 | FP 12/60, FN 18/51 | FP 12/60, FN 18/51 | FP 15/57, FN 15/51 |
| R6 R4g and canonical | FP 3/60, FN 21/51 | FP 3/60, FN 21/51 | FP 3/60, FN 21/51 | FP 3/57, FN 21/51 |
| R2 member blocked reading the terminal | FP 9/60, FN 9/51 | FP 0/60, FN 51/51 | FP 0/60, FN 51/51 | n/a |
| R2b R2, or a wait set that is the terminal | FP 24/60, FN 3/51 | FP 0/60, FN 51/51 | FP 0/60, FN 51/51 | n/a |
| R3 R2b vetoed by S3 | FP 19/60, FN 3/51 | FP 0/60, FN 51/51 | FP 0/60, FN 51/51 | n/a |
| R5 S4 and (R1 or R2b), not vetoed | FP 13/60, FN 15/51 | FP 0/60, FN 36/51 | FP 0/60, FN 36/51 | n/a |
| R7 R2b and canonical, not vetoed | FP 0/60, FN 12/51 | FP 0/60, FN 51/51 | FP 0/60, FN 51/51 | n/a |
| R2w a thread asleep in wait_woken | FP 12/60, FN 9/51 | FP 12/60, FN 9/51 | FP 12/60, FN 9/51 | n/a |
| R7w R2w and canonical, not vetoed | FP 3/60, FN 12/51 | FP 3/60, FN 12/51 | FP 3/60, FN 12/51 | n/a |
| R8 R7w or R1 | FP 3/60, FN 9/51 | FP 3/60, FN 9/51 | FP 3/60, FN 9/51 | n/a |
| R9 R7 or R1 | FP 0/60, FN 9/51 | FP 0/60, FN 36/51 | FP 0/60, FN 36/51 | n/a |
| R5m S4 and R1, not vetoed | n/a | n/a | n/a | FP 0/57, FN 36/51 |
| R8m R6 or R1 | n/a | n/a | n/a | FP 3/57, FN 21/51 |

What the counts say:

- **S1** (R1) is precise and narrow: it never fires wrongly, and catches the
  password prompts only.
- **S2** (R2) flags `less`, which reads `/dev/tty`, and the two programs
  built with a thread reading the terminal; it misses `sudo` (unreadable),
  node (an epoll wait) and the stopped job. Widening it to wait sets (R2b)
  catches node and `fzf` but flags every raw-mode program and the shell's own
  prompt, including the one that follows `cp-large`. S3's veto (R3) removes
  only what works (`fool-thread`, `fool-raw-poll`); the idle dev server's
  thread reading the terminal stays a false positive. Canonical mode (R7) is
  what separates a prompt from an interactive program: every one of R2b's
  false positives turns canonical mode off.
- **The position matters only for the syscall file.** At scope 1 the unrelated
  reader gets `EPERM` for every `syscall` read, so R2, R2b, R3 and R7 never
  fire for it; at scope 2 neither position can read it. The `wchan` rules
  score the same from every position at every scope, and pay for it with the
  socket read: `wait_woken` doesn't say which kind of file the read is on. At
  scope 0, where both positions read the syscall, R2b differs by one row
  (`fool-raw-poll/10s`: the busy loop was in `pselect6` at the ancestor's read
  and running at the unrelated one's).
- **S4** alone (rule R4) is the weakest rule here, and corroborating it (R5)
  only helps where S2's syscall reads. Gating it on a job in the foreground
  (R4g) removes the shell's prompt; canonical mode (R6) removes the
  full-screen programs and leaves the `Continue? [y/N]` that only sleeps,
  which no signal here can tell from a prompt. Rule R4 flags 17 rows at scopes
  0 and 2 against 16 at scope 1, and R3 and R5 one more at scope 0, for one
  reason: `cp-large` had ended by its `2s` point in those runs.

## 3. The Yama matrix

`access-linux.json` has one row per scope, target and position, each cell the
file's answer: `ok` or the `errno`. The targets: a same-user job in the
prober's PTY (`sleep 300`, the shell's child), `sudo` at its password prompt
(setuid root), an orphan whose parent exited (reparented to the container's
`init`), and the same orphan with the prober set as child subreaper
(`PR_SET_CHILD_SUBREAPER`). The unrelated reader is the prober's child in a
session of its own: not an ancestor of any target. For spyc, the `ancestor`
rows stand for a tab it started and the `unrelated` rows for one it took back.

### Access on linux

| Scope | Target | Position | Target uid/ppid | fd0_link | fd_list | fdinfo0 | io | schedstat | stat | status | syscall | task_syscall | wchan |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | same-user | ancestor | 1000/752 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 0 | same-user | unrelated | 1000/752 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 0 | root-owned | ancestor | 0/756 | EACCES | EACCES | EACCES | EACCES | ok | ok | ok | EACCES | EACCES | ok |
| 0 | root-owned | unrelated | 0/756 | EACCES | EACCES | EACCES | EACCES | ok | ok | ok | EACCES | EACCES | ok |
| 0 | reparented | ancestor | 1000/1 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 0 | reparented | unrelated | 1000/1 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 0 | reparented-to-subreaper | ancestor | 1000/751 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 0 | reparented-to-subreaper | unrelated | 1000/751 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 1 | same-user | ancestor | 1000/1169 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 1 | same-user | unrelated | 1000/1169 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 1 | root-owned | ancestor | 0/1173 | EACCES | EACCES | EACCES | EACCES | ok | ok | ok | EACCES | EACCES | ok |
| 1 | root-owned | unrelated | 0/1173 | EACCES | EACCES | EACCES | EACCES | ok | ok | ok | EACCES | EACCES | ok |
| 1 | reparented | ancestor | 1000/1 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 1 | reparented | unrelated | 1000/1 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 1 | reparented-to-subreaper | ancestor | 1000/1168 | ok | ok | ok | ok | ok | ok | ok | ok | ok | ok |
| 1 | reparented-to-subreaper | unrelated | 1000/1168 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 2 | same-user | ancestor | 1000/1585 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 2 | same-user | unrelated | 1000/1585 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 2 | root-owned | ancestor | 0/1589 | EACCES | EACCES | EACCES | EACCES | ok | ok | ok | EACCES | EACCES | ok |
| 2 | root-owned | unrelated | 0/1589 | EACCES | EACCES | EACCES | EACCES | ok | ok | ok | EACCES | EACCES | ok |
| 2 | reparented | ancestor | 1000/1 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 2 | reparented | unrelated | 1000/1 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 2 | reparented-to-subreaper | ancestor | 1000/1584 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |
| 2 | reparented-to-subreaper | unrelated | 1000/1584 | ok | ok | ok | ok | ok | ok | ok | EPERM | EPERM | ok |

Read across:

- **Yama gates `syscall` only.** Scope 0 admits both positions; scope 1 admits
  the ancestor and refuses the unrelated reader (`EPERM`); scope 2 refuses
  both. Every other file the signals use (`wchan`, `stat`, `status`, `fd/`,
  `fdinfo/`, `io`, `schedstat`) reads at every scope from both positions: they
  need `PTRACE_MODE_READ`, and Yama gates only attaching.
- **An orphan loses the ancestor.** At scope 1 a reparented process refuses the
  prober too: it is no longer the prober's descendant. With the prober as its
  subreaper it is again, and reads.
- **Root-owned is refused at every scope and from both positions** (`EACCES`
  for `syscall`, `fd/`, `fdinfo/`, `io`), and `wchan` reads `0`; `stat`,
  `status` and `schedstat` stay readable.
- The root-owned target is root in the container's user namespace, which the
  kernel's checks treat as root against the probe's user; it is not root on the
  VM.

### Access on macos

| Scope | Target | Position | Target uid/ppid | bsdinfo | listfds | listthreads | rusage | taskallinfo |
|---|---|---|---|---|---|---|---|---|
| n/a | same-user | ancestor | 501/60300 | ok | ok | ok | ok | ok |
| n/a | same-user | unrelated | 501/60300 | ok | ok | ok | ok | ok |
| n/a | root-owned | ancestor | None/None | EPERM | EPERM | EPERM | EPERM | EPERM |
| n/a | root-owned | unrelated | None/None | EPERM | EPERM | EPERM | EPERM | EPERM |
| n/a | reparented | ancestor | 501/1 | ok | ok | ok | ok | ok |
| n/a | reparented | unrelated | 501/1 | ok | ok | ok | ok | ok |

macOS has no Yama: both positions read a same-user process, an orphan included,
and neither reads a root-owned one.

## 4. Cost per read

One observation of a foreground group of 1, 10 and 100 processes (`sleep`s in
one group), 50 times after 3 to warm up: the full read (`tcgetpgrp`,
`tcgetattr`, finding the group's members, then every member's S2 and S3), and
the members alone with the group already known. "Instrumented calls" counts the
probe's own syscalls (`probe/src/count.rs`); on Linux `strace` counted an
unrelated reader's first read between two marks, as a check.

### Cost on linux

| Group | Members | /proc entries | Full read µs (median, p90) | Instrumented calls | strace calls | Members only µs (median, p90) | Calls |
|---|---|---|---|---|---|---|---|
| 1 | 1 | 6 | 184, 235 | 69 | 87 | 88, 125 | 39 |
| 10 | 10 | 15 | 507, 559 | 456 | 494 | 418, 459 | 390 |
| 100 | 100 | 105 | 4231, 4365 | 4326 | 4556 | 3751, 3860 | 3900 |

### Cost on macos

| Group | Members | /proc entries | Full read µs (median, p90) | Instrumented calls | strace calls | Members only µs (median, p90) | Calls |
|---|---|---|---|---|---|---|---|
| 1 | 1 | 1 | 17, 54 | 11 | — | 5, 16 | 8 |
| 10 | 10 | 10 | 140, 162 | 83 | — | 112, 131 | 80 |
| 100 | 100 | 100 | 728, 1023 | 803 | — | 693, 973 | 800 |

- **Linux costs about 39 syscalls and 37 µs per member**, as the probe reads
  it: every thread's `stat`, `wchan` and `syscall`, and every descriptor's
  `readlink` (the members-only medians, 88 µs for 1 and 3,751 µs for 100).
  Finding the group walks `/proc` and reads each process's `stat`: the
  container had 6 to 105 entries, and each cost four syscalls and about 4 µs
  (the full read less the members alone, 96 µs at 6 entries and 480 µs at
  105), so on a desktop with a thousand processes the walk alone is about
  4,000 syscalls and 4 ms. This is spyc's cost whichever process reads.
- **macOS costs about 8 calls and 7 µs per member**, and one call finds the
  group (`proc_listpgrppids`).
- **`strace` counted 87, 494 and 4,556 against the instrumented 69, 456 and
  4,326**: the probe's estimate of two `getdents` per directory listing runs
  low.

## 5. What the jar's position would add

The jar holds the master and is the program's parent for as long as the
program runs, whatever becomes of the spyc that started it. Measured against
spyc's two positions, it adds:

- **To the settings and the group, nothing measured.** `tcgetattr` on the
  master and on the slave opened by path gave the same settings in every row
  pair, and `tcgetpgrp` on the master the same group as `tpgid` or `e_tpgid`
  by pid (333 pairs on Linux, 108 on macOS). What the master spares spyc is
  opening the slave, whose effects weren't measured ("Open questions").
- **The syscall for a tab spyc took back, at scope 1.** The jar reads
  `/proc/<pid>/task/<tid>/syscall` at scopes 0 and 1 whoever owns the tab;
  spyc reads it at scope 1 only for a tab it started. For a tab spyc took
  back, at scope 1, that is R9 in place of R8: 3 false positives of 60 fewer
  (the three `recv-stall` rows), and the same 9 misses. At scope 0 both read
  it, and at scope 2 neither (Yama matrix).
- **Orphans, as child subreaper.** A member whose parent exits is reparented
  away from the prober and refuses the syscall at scope 1 (`reparented`); with
  the prober as child subreaper it reads again (`reparented-to-subreaper`).
  The corpus has no case whose waiting member is an orphan.
- **On macOS, nothing.** There is no Yama; the unrelated reader read every
  `proc_info` call the ancestor did, an orphan included (`access-macos.json`).
- **Its cost** (section 4): one `ioctl` for the settings, and for the syscall
  one read of one file per thread of each foreground member. The rest of the
  full read is spyc's to make in either case.

What the jar does today: it reads the foreground group with `tcgetpgrp` on the
master at each read of output (`crates/spyc-jar/src/jar/life.rs:116-118`), at
each wake of its reaper (`:213`) and at each message from the tab's owner
(`crates/spyc-jar/src/jar/conn.rs:179-183`), with no timer (`life.rs:235-236`),
and sends it as `Foreground { pgid }` (`crates/spyc-jar/src/proto.rs:203-207`);
`end` reads it to hang the group up (`crates/spyc-jar/src/held.rs:440-445`).
That is the first half of the jar's requirement R4
(`docs/JAR_PROTOCOL.md:127`), "which process group is in the foreground"; the
second half, "what are the terminal settings", has no code: there is no
`tcgetattr` on the master in `crates/spyc-jar/src`. The one `tcgetattr` there
saves an attaching terminal's own settings before raw mode
(`crates/spyc-jar/src/attach.rs:81`), and spyc's only one is its own standard
input (`src/terminal.rs:497`). R4's "Why" says the group can be read only by
the master's holder, as do `crates/spyc-jar/src/jar/life.rs:353-354` and
`crates/spyc-jar/src/proto.rs:203-204`; by pid, an unrelated same-user process
read the same group in every row, and only `tcgetpgrp` on the slave failed for
it, with `ENOTTY` (`obs.extra.tcgetpgrp_on_slave` in every `unrelated` row).
R4's text is ruled on elsewhere; this report cites it and proposes nothing for
it. Appendix A keeps the capability the spike first sketched, not planned.

## 6. What is left to the scrape

On macOS: every prompt that echoes, in canonical mode (`[y/N]`, a username, a
host key, `rm -i`, `input()`, a Go `ReadString`), which R8m catches from S4
with a job in the foreground, with only a printed-then-sleeping
`Continue? [y/N]` against it; every silent `read`, which no signal here
catches; and every raw-mode prompt (node's `readline`, `gum`), which reads
exactly like `vim`, `less` and `top` by every signal on macOS. On Linux the
raw-mode prompts are the scrape's too: their wait looks like any full-screen
program's. On both, a job stopped by `SIGTTIN` is seen only by a scan of the
terminal's processes.

## Other unprivileged signals

- **The foreground group, by pid.** Both platforms publish each process's
  terminal foreground group: `tpgid` in `/proc/<pid>/stat` (field 8),
  `e_tpgid` in `proc_bsdinfo`. Every unrelated row's `fg` equals its ancestor
  row's.
- **The settings, by path.** A same-user process can open the slave by its
  path (`O_NOCTTY`, `O_NONBLOCK`) and `tcgetattr` it; every unrelated row's S1
  equals its ancestor row's on both platforms. spyc can read S1 without the
  jar, at the cost of briefly holding the slave open.
- **Stopped jobs, by controlling terminal.** A job stopped by `SIGTTIN` leaves
  the foreground to the shell, so no foreground signal sees it, but a scan for
  processes whose controlling terminal is the slave finds it in state `T`
  (`linux/1/ttin-job/2s/ancestor`, `macos/n/a/ttin-job/2s/ancestor`,
  `obs.session`). Nothing unprivileged says which signal stopped it, so a job
  stopped with `^z` reads the same.

## The calls spyc would make

- **Linux:** `std::fs` reads of `/proc/<pid>/stat`, `/proc/<pid>/task/<tid>/wchan`
  and, where Yama lets it, `/proc/<pid>/task/<tid>/syscall` for each thread of
  each member; `readlink` of `/proc/<pid>/fd/<n>`; `/proc/<pid>/fdinfo/<epfd>`
  for an epoll set. No new dependency.
- **The settings:** the slave opened by path, then
  `rustix::termios::tcgetattr`; spyc already depends on rustix with `termios`
  (`Cargo.toml:215`).
- **macOS:** the `libproc` crate spyc already depends on (`Cargo.toml:249`)
  covers `proc_pidinfo` (`TaskAllInfo`, `ListThreads`, `ThreadInfo`,
  `ListFDs`) and `proc_pid_rusage`. `libproc` 0.15 implements `pidfdinfo`
  only for sockets (`libproc-0.15.0/src/libproc/net_info.rs:38`), so a
  descriptor's vnode path and a kqueue's knotes would need a `#[repr(C)]` type
  implementing its `PIDFDInfo` trait, or FFI as the probe uses.

## Limits

- **The rules were scored on the corpus they came from.** Each rule was
  written after looking at these rows, and no held-out set tested it. The
  counts describe this corpus; they are not rates to expect elsewhere.
- **One run per case.** On Linux each case ran once at each scope, three runs
  in all; they differ where timing did (`cp-large` at `2s`, `fool-raw-poll`'s
  busy loop), never in a case's settings. macOS ran each case once.
- **17 terminal cases at three time points, not 51 trials.** The points of a
  case are one program read 250 ms, 2 s and 10 s into its quiet, and they
  mostly agree: a count of 9 of 51 is three cases.
- **bash only**, as the tab's shell (`3.2` on macOS, `5.2` on Linux); `read-zsh`
  runs zsh as a job.
- **One kernel, on `aarch64`, in a container**: `6.19.7` on the podman
  machine's VM, and one Mac. `ptrace_scope` is the VM kernel's own setting, so
  the Yama rows are real; the root-owned target is root only inside the
  container's user namespace.
- **`wchan` names a kernel function, not an interface.** Another kernel's
  version or configuration can rename or inline the function a terminal read
  sleeps in. The compiler's suffixes in these names
  (`poll_schedule_timeout.constprop.0`, `do_sigtimedwait.isra.0`) show how
  close to the build the names are.
- **Not covered:** `raw-gum` on Linux (gum not installed); `raw-fzf` on macOS
  (fzf not installed); `dd-direct` on macOS (not this platform).
- **macOS's Python is `3.15`** and Linux's `3.11`, so the REPLs differ (PyREPL
  against readline); both turn canonical mode and echo off.

## Open questions for 3.1

In priority order; none was measured, and each says what would settle it.

1. **zsh and fish as the tab's shell.** Every row has bash as the tab's shell.
   The shell sets the prompt's terminal settings, which R7, R9, R6 and R8m
   gate on, runs job control, and is what `shell-prompt`, `read-builtin` and
   `ttin-job` measure. Settles it: the corpus rerun with zsh and with fish as
   the tab's shell, on both platforms, scored by the same `analyze.py`.
2. **The shell's prompt marks (OSC 133) as the source of "a job is in the
   foreground".** spyc already takes the shell's prompt start (`133;A`) as the
   end of what it ran (`src/pane/engine_ghostty/replies.rs:202-217`,
   `src/pane/engine.rs:157-158`), and where no mark comes it takes the shell's
   return to the foreground instead (`src/app/shell_agents.rs:113-122`). The
   spike never measured marks; bash as run here emits none. R4g, R6 and R8m
   take "a job, not the shell, holds the foreground" from `tcgetpgrp`.
   Settles it: in the zsh and fish runs, with each shell set to emit marks,
   record each point's last mark beside `tpgid`, and score R4g, R6 and R8m on
   each.
3. **The syscall file read from spyc's own depth, on a tab it started.** R9's
   score for a tab spyc started rests on spyc reading
   `/proc/<pid>/task/<tid>/syscall` at scope 1 as the probe's `ancestor` did.
   spyc sits one generation above the probe's `ancestor` (spyc, the jar, the
   shell, a job), and a job's own children one further; the matrix read the
   shell's child from its grandparent and no deeper. Yama's scope 1 admits any
   ancestor, so the depth alone should not matter, but nothing here read the
   file from spyc's process, through a real jar, or from the thread spyc would
   read on. Two cases also leave spyc's line of descent: a member whose parent
   exits is reparented away from the jar (the jar is not a subreaper; section 5),
   and a tab spyc took back has no ancestor at all. Settles it: a Linux test in
   spyc's harness that starts a tab through a real jar and reads `syscall` and
   `wchan` from spyc's process for the shell, a job, a job's grandchild
   (`make` running a recipe that reads the terminal), a job that double-forks
   and whose middle process exits, and `sudo` at its prompt, at
   `ptrace_scope` 0, 1 and 2; then the same reads after a take-back, where
   scope 1 should refuse every one.
4. **Reading the settings by the slave's path.** It is spyc's only way to S1,
   and so to R1, R7, R8, R9 and R8m. Not measured: what holding the slave open
   does at the program's exit (whether the master's hangup waits for it, and
   what the tab then sees; the jar ends a program's output at its exit once
   the PTY is empty, not at end-of-file, `crates/spyc-jar/src/jar/life.rs:80-88`,
   and itself opens the slave by path for its start notice, `life.rs:337-351`);
   and how a reused pty is told apart, since a tab's slave path names another
   terminal once its number is reused. Settles it: a test in the jar's harness
   that holds the slave across the program's exit and records what the tab
   sees and when, and one that checks the path's device against the shell's
   controlling terminal (`tty_nr` in `/proc/<pid>/stat`, `e_tdev` in
   `proc_bsdinfo`) before each read.
5. **x86_64 and the WSL2 kernel.** One `aarch64` kernel was measured. Whether a
   terminal read sleeps in `wait_woken` there, whether `wchan` reads at all,
   and which `ptrace_scope` the system ships with decide between R8 and R9.
   Settles it: the Linux corpus run on an x86_64 host and under WSL2, at the
   scope each ships with as well as 0, 1 and 2 where it can be set.
6. **A socket veto for the `wchan` rule.** From spyc's position on Linux, R8's
   only false positive is the blocking socket read (`recv-stall`):
   `wait_woken` doesn't tell a socket read from a terminal read. A candidate:
   a member asleep in `wait_woken` that holds a connected TCP socket is not
   called a terminal wait. Its `/proc/<pid>/fd/*` links (`socket:[inode]`)
   matched against `/proc/<pid>/net/tcp` and `tcp6` (the member's own network
   namespace, not the reader's `/proc/net`) need `PTRACE_MODE_READ`, as
   `wchan` does, so Yama doesn't gate them and spyc can read them from either
   position; the files' `rx_queue` and `tx_queue` columns could refine it. On
   macOS the probe never read sockets; `libproc` 0.15's safe
   `pidfdinfo::<SocketFDInfo>` (`libproc-0.15.0/src/libproc/net_info.rs:15`)
   gives each socket's state and buffer counts (`soi_rcv.sbi_cc`,
   `soi_snd.sbi_cc`). The cost to measure is a program that prompts while it
   holds a connection, which the veto would miss. The observation files record
   each member's terminal descriptors and a count of all, not the others' kind,
   so the corpus can say only this much: `recv-stall`'s thread reads a socket
   (`recvfrom` on descriptor 3, `linux/1/recv-stall/2s/ancestor`), and the veto
   would clear its 3 rows from R7w and R8; `ssh` holds one descriptor beyond
   its four terminal ones at both prompts (`fds.count` 5,
   `linux/1/ssh-hostkey/2s/unrelated`), presumably its connection, so the veto
   would add `ssh-hostkey`'s 3 rows to R8's misses, while R1 still catches
   `ssh-password`; `git-remote-http` holds four non-terminal descriptors at its
   prompts, of unknown kind. `devserver-idle`'s thread waits in `accept4` on a
   listening socket, not a connected one, and R7w and R8 already pass it over
   (canonical mode off); it is a false positive of R2 and R2w only, which a
   veto on connected sockets wouldn't clear. Settles it: the corpus rerun with
   each member's socket table read, on Linux and macOS, scoring R2w, R7w and
   R8 with and without the veto, and a case that prompts while connected (`ssh`
   to the local `sshd` with echo on, or a fixture that connects, then reads the
   terminal in canonical mode with echo on).
7. **`TIOCOUTQ`, the slave's times, and the children walk.** The bytes typed
   and not yet read (`TIOCOUTQ` on the master; spyc, without the master, would
   need its counterpart on the slave by path), which would say whether the
   program reads at all; the slave's access and modification times, which
   Linux moves on terminal reads and writes; and walking
   `/proc/<pid>/task/<tid>/children` below the shell in place of the whole of
   `/proc` (section 4: about 4 µs and four syscalls a process). Settles it: each
   added to the probe's `observe` and the corpus rerun; the walk timed in
   `cost` against the `/proc` walk.

## Changes on main since the measurements

Checked from `ee035a3` to `2f799544e`. None overturns a conclusion; each
changes a citation or the comparison above.

- **The protocol left `docs/drafts/`** (#1377): `docs/JAR_PROTOCOL.md`, R4 at
  line 127, "How the protocol grows" at lines 1090-1102.
- **The reaper's 200 ms timer is gone.** The jar reads the foreground group at
  each output read, each reaper wake and each message from the owner, and keeps
  no timer for it (section 5).
- **The jar starts its program with every signal at its default** (#1696), so
  the probe's start no longer matches it line for line ("Method"); nothing
  measured depends on it.
- **The jar's dependencies:** nix is now on Linux and macOS, with `process`,
  `signal`, `socket` and `user` (`crates/spyc-jar/Cargo.toml:35-36`), and
  signal-hook on every platform but macOS (`:41-42`). Only Appendix A cites
  them.
- **Line numbers moved** in `crates/spyc-jar/src/pty.rs`,
  `crates/spyc-jar/src/jar/life.rs`, `crates/spyc-jar/src/held.rs`,
  `crates/spyc-jar/src/attach.rs`, `crates/spyc-jar/src/lib.rs`,
  `crates/spyc-jar/Cargo.toml`, `src/terminal.rs` and `Cargo.toml`; every
  citation here is to `main`.
- **Unchanged:** spyc starts each jar as its child (`src/pane/jar/mod.rs` at
  both), and the jar's PTY is opened as the probe opens one.

## Files

- `probe/`: the probe. `run` runs the corpus, `yama` the access matrix,
  `cost` the cost table; `observe`, `access` and `pty-child` are steps they
  spawn. Its dependencies: rustix with the jar's features, `anyhow`,
  `serde_json` for its own output, and `libc`, for the `tcgetattr` cross-check
  and macOS's `proc_info` calls.
- `fixtures/`: the local servers, the programs built to fool a rule, the Go
  reader and the `make` file.
- `run.sh`, `linux.sh`, `merge.py`, `Containerfile`: the rerun.
- `analyze.py` and its output `analysis.md`.
- `observation-linux.json`, `observation-macos.json`: the rows.
  `access-*.json`, `cost-*.json`: sections 3 and 4.

## Appendix A: a jar capability (not planned)

**Not planned.** The spike's first frame asked what the jar could add, and
sketched this. It is kept for a later decision, with its citations checked
against `main`; no part of the 3.1 feature depends on it.

**The calls.**

- Both platforms: `rustix::termios::tcgetattr(&master)`, beside the
  `tcgetpgrp` the jar already makes (`crates/spyc-jar/src/jar/life.rs:356`).
  No new dependency or feature.
- Linux, for the syscall: `std::fs` reads of `/proc/<pid>/task/<tid>/syscall`
  for each thread of each member, plus `readlink` of `/proc/<pid>/fd/<arg0>`
  for the read family and `/proc/<pid>/fdinfo/<epfd>` for `epoll_pwait`. No new
  dependency. Group membership needs a walk of `/proc` (section 4) or of
  `/proc/<pid>/task/<tid>/children` below the program, which this spike didn't
  measure.
- Linux, optional: `rustix::process::set_child_subreaper`, in rustix's
  `process` feature, which the jar has. With it, a member whose parent exits
  is reparented to the jar, and stays readable at scope 1
  (`reparented-to-subreaper` rows). It changes what the jar reaps, so it is a
  decision of its own.
- macOS: nothing beyond `tcgetattr`. The jar can't take the FFI route for
  `proc_info`: it forbids `unsafe` (`crates/spyc-jar/Cargo.toml:44-47`,
  `crates/spyc-jar/src/lib.rs:33`).

**The raw facts a reply would carry.** Named, so spyc needn't know the jar's
platform, and classified by nothing:

```text
terminal:  echo, icanon, isig, iexten, echonl, icrnl, ixon, opost (booleans),
           vmin, vtime (u8), foreground pgid (u32)
waits:     Linux only, one per thread of each foreground member:
           pid, tid, state (the stat letter), syscall number, arg0, arg1,
           arg0_is_pty (bool: arg0 names a descriptor whose target is this
           jar's slave or /dev/tty), epoll_has_pty (bool), or the errno
```

`arg0_is_pty` compares a `readlink` result with the slave's path: a fact about
identity, not a judgement. The jar would parse no output to produce any of it.

**How it would arrive.** As a capability in the `hello` ("How the protocol
grows", `docs/JAR_PROTOCOL.md:1090-1102`), say `terminal-state`, with an
ancillary request and its answer, so a jar or spyc that doesn't know them skips
them. spyc would ask when it has a decision pending (output quiet, a scrape
matched); the jar would keep no history and start no timer for it, as it keeps
none for the foreground group today (section 5).

**What it would cost the jar.** One `ioctl` for the settings; on Linux one read
per thread for the syscall files. The rest of the probe's read (threads,
`fd/`, `fdinfo/`), about 39 syscalls and 37 µs per member in all, spyc can
read itself.

**Calling `tcgetattr` in the jar.** `rustix::termios::tcgetattr(&master)` needs
nothing new: the jar depends on rustix with the `termios` feature
(`crates/spyc-jar/Cargo.toml:29`) and holds the master as an `OwnedFd`. It is
safe, takes `AsFd`, so no raw descriptor outlives its owner, and returns a
`Termios` whose flags are typed (`LocalModes::ECHO`, `ICANON`, `ISIG`) and
whose control characters index by `SpecialCodeIndex::VMIN`. On Linux it issues
`TCGETS2` and falls back to `TCGETS` where that is refused (rustix 1.1.6,
`src/termios/tc.rs:8-32`, `src/backend/linux_raw/termios/syscalls.rs:34-67`); on
macOS it is the C library's `tcgetattr`. The probe reads every row's settings
through it and again through libc's `tcgetattr` on the same descriptor:
`c_lflag` agreed in all 882 rows (`s1.libc_lflag_agrees`). The alternatives:

- **nix** (`nix::sys::termios::tcgetattr`) is also safe and takes `AsFd`; the
  jar has nix on Linux and macOS with `process`, `signal`, `socket` and
  `user` (`crates/spyc-jar/Cargo.toml:35-36`), and would need its `term`
  feature to do what rustix already does.
- **termios** (`termios::tcgetattr(RawFd, &mut Termios)`) is a new dependency
  over libc, and takes a `RawFd`, giving up I/O safety.
- **libc** (`libc::tcgetattr`) is `unsafe`, which the jar forbids.

And three things about how:

- **Read the master, never a held slave.** The master reflects the slave's
  settings on both platforms (section 1, S1). The jar drops its slave once the
  program has it (`crates/spyc-jar/src/pty.rs:56-61`, where `start` consumes
  it); keeping one open would keep the slave alive past the program's exit.
- **Send named flags, not raw words.** The bit values differ: `ICANON` is
  `0x2` on Linux and `0x100` on macOS (`s1.lflag` `0x8a33` in
  `linux/1/sudo/2s/ancestor` against `0x8a31` in `linux/1/s1-confirm/2s/ancestor`;
  `0x5c3` in `macos/n/a/sudo/2s/ancestor` against `0x200004c3` in
  `macos/n/a/s1-confirm/2s/ancestor`).
- **It costs one `ioctl`.** The cost table's single-member row includes it.
