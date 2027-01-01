# Design note: a saved process's exact identity (#1708)

> **Shipped (v3.0.0, 2026-12-23) — archived as historical record.** Built in
> #1836 for [#1708](https://github.com/Tripstack-Corp/spyc/issues/1708).

**Status:** approved and built on `fix/exact-process-identity-1708` (see "What was built" at the end). **Follows:** #1697. **Milestone:** 3.0, an rc.1 blocker.

## The problem

spyc tells a saved process from a later one with the same pid by a start
time in seconds since the epoch, compared within `START_SLACK_SECS` (2 s)
by `proc_group::saved`. Those seconds are worked out, not read: on Linux
from the boot's start plus `starttime` ticks (#1697 keeps the boot's start
in `<state>/boot/<boot_id>`), on macOS from `pbi_start_tvsec`, the second of
the fork. That leaves four cases the comparison can't tell apart:

- **A pid reused within the slack.** A process that took the pid up to 2 s
  after the saved one reads as `Saved::Ours`. macOS pids wrap at 99,999, so on
  a busy machine this is a short race, not a theory. `take_over` compares
  seconds for equality, so a reuse within the same second is signalled.
- **Clock steps.** #1697 fixed Linux for starts it reads; a start saved by an
  older build before a step still mismatches until that boot ends, and a boot
  file swept mid-boot is made again from `btime` as it reads then.
- **The macOS `kern.boottime` gap.** A step moves `kern.boottime`, so
  `left_of`'s boot check, for a program already gone, can read a step forward
  past its start as a boot after it, count nothing it left, and start a
  restart beside a survivor.
- **The one-boot upgrade window.** Records written before a new field exists
  can't carry it; they keep today's comparison until rewritten or their boot
  ends.

## The proposed fields

Beside today's seconds, which are always still written, three optional fields,
each named for its unit so a record from another platform (a shared home) can
never be compared in the wrong unit:

| Field | Linux | macOS |
|---|---|---|
| `boot_id` | `/proc/sys/kernel/random/boot_id`, read as `boot.rs` reads it now | `kern.bootsessionuuid` (see the safe-API question) |
| `start_ticks` | `/proc/<pid>/stat` field 22, as `read_start` already parses it | absent |
| `start_us` | absent | `pbi_start_tvsec * 1_000_000 + pbi_start_tvusec`, from the same `proc_bsdinfo` read |

Neither start moves with the clock, and with the boot id each names one
process for the whole boot. In Rust, `boot_id` is a 16-byte `Copy` type
(`uuid::Uuid`, already a dependency) written as the usual hyphenated text, so
`JarProcess` stays `Copy` and `Hash`. On `JarProcess` the fields are `boot_id`,
`start_ticks` and `start_us`; on `Manifest`, beside `process_started`, they are
`process_boot_id`, `process_start_ticks` and `process_start_us`.

**The safe-API question.** Linux needs no `unsafe`: both reads are plain file
reads. macOS's `start_us` comes from `libproc::pidinfo::<BSDInfo>`, which spyc
already calls. `kern.bootsessionuuid` has no safe reader among spyc's current
crates: `rustix`, `nix` and `sysinfo` expose no `sysctlbyname`. The choices
are the `sysctl` crate (a safe wrapper, one more dependency), one `unsafe`
call with a `// SAFETY:` comment, or no macOS boot id. The process's unique id
(`p_uniqueid`, a per-boot counter) would also order starts exactly, but
`libproc` 0.15 has no flavour for `PROC_PIDUNIQIDENTIFIERINFO`, so it needs
`unsafe` too; this note doesn't propose it. Reading launchd's own start as a
boot id fails: a user can't read pid 1's `proc_bsdinfo`.

## Old and new records, both directions

- **A newer spyc reads an older record:** the fields are `#[serde(default)]`
  and absent, so it compares as today, seconds with slack.
- **An older spyc reads a newer record:** nothing in `src/state/sessions`
  denies unknown fields, so 3.0 ignores them and reads `started` and
  `process_started`, which a newer spyc keeps writing. When 3.0 rewrites the
  file the fields are dropped, and the next newer spyc falls back again.
- **No version bump.** `MANIFEST_VERSION` stays 3: a bump would make 3.0 skip
  the file, and with it every jar the file names.
- **Records upgrade as they are confirmed.** A restore that takes a jar back
  reads its program afresh (`connect`'s `jar::process_of`), and the jar's own
  process, where only carried from the record, is read afresh once it judges
  `Ours`, so the next save writes the fields. A record only carried forward (a `[jar lost]` tab, an `unopened`
  one) keeps what it had. An `Unconfirmed` process is never recorded afresh.

## How each check compares

One rule, in `proc_group::judge_exactly`, given the saved identity and what
reads now, checked in this order:

1. Another user's process is `NotOurs`; no process at the pid is `Gone`.
2. Both sides carry a `boot_id` and they differ: `Gone`. No process of an
   earlier boot survives it.
3. Both sides carry the same exact start field: `Ours` when equal, else
   `Gone`. No slack. This comes before the next step, so a process whose
   seconds can't be read (#1697's boot start not kept) is still judged
   exactly.
4. A start that can't be read is `Unconfirmed`, as now.
5. Otherwise: today's seconds within `START_SLACK_SECS`.

An exact field of 0, or of the wrong shape, is none, and a record holding
one still loads (#1438's rule). Ticks without a `boot_id` are compared with
nothing.

- **`saved`, `jar::held`, `jar::runs`, `jar::unreached`:** take a
  `JarProcess` and apply the rule; their callers don't change.
- **`Manifest::running` and `another_spyc_runs`:** `judged` passes the
  manifest's identity; `own_start_secs` becomes `own_identity`, read once.
- **`left_of` (what replaces its boot check):** when the program's record and
  this boot both have a `boot_id`, a different one means nothing of the
  program is left (an empty list), and the same one passes the boot check
  without reading a boot time. A member counts when its exact start is no
  earlier than the program's; on Linux ticks give an exact order, on macOS
  `start_us` is still wall time at the fork, so a step back between the two
  forks can misorder them (kept within today's slack). With no boot id on
  either side, today's `boot_time` check stays, and with it the macOS gap.
- **`spyc attach` (`session_spyc`, `gone`, `take_over`):** nothing here is
  saved. Each reads an identity and compares it with one read moments later in
  the same process, so `take_over` compares exact identities and never
  signals a pid reused in the same second. `replaced_since`, which compared a start
  with a file's time and needed seconds, stayed as it was; #2379 removed it, as
  the session's spyc now says itself whether it was replaced.

## The jar and version 1

Nothing in the jar changes. Its describe store (R18) names `pid` and
`program_pid`, and spyc reads each process's identity itself, as
`process_of` reads the start now. The upgrade blob carries only `child_pid`;
an `exec` keeps both `starttime` and `p_start`, so a jar or spyc upgraded in
place keeps its exact identity. No frame, blob or describe key is added, and
`tests/wire_v1.rs` is untouched.

## Tests

Each watched failing first:

- **The rule, pure:** `judge` with equal exact starts is `Ours`; with a start
  1 s later in seconds but a different exact start, `Gone` (today's `Ours`,
  the reuse-within-slack red); a different `boot_id`, `Gone`; one side
  without fields, today's verdicts, so every existing `judge` test stands.
- **A clock step moves no exact identity:** `CLOCK_STEP` and `KEEP_FAILS`
  change no `start_ticks` or `start_us` read of a live process, and with
  `KEEP_FAILS` set a Linux process with exact fields is `Ours`, not
  `Unconfirmed`.
- **`left_of`:** a program record from another boot (a made-up `boot_id`)
  finds nothing though its pid's group runs; the same boot finds the survivor.
- **Cross-version serde:** a 3.0 manifest fixture (no fields) loads and
  compares by seconds; a new manifest read into a frozen copy of 3.0's
  `Manifest` and `JarProcess` shapes loads with its seconds intact; `version`
  stays 3.
- **Upgrade as confirmed:** a restore of a jar saved without fields saves them
  next; an `Unconfirmed` one saves none.
- **`take_over`:** a client whose pid reads a different exact start isn't
  signalled.
- Linux paths in the `ec-linux` container and `make lint-linux`.

## The owner's decisions

1. **macOS boot id:** none in 3.0. `left_of`'s macOS `kern.boottime` gap
   stays the one known gap there.
2. **macOS start:** `start_us` alone; no `p_uniqueid`.
3. **Shape:** flat optional fields.
4. **Slack:** seconds within `START_SLACK_SECS` stay the fallback, for good,
   for a record without the exact fields.
5. **Known gaps:** rewritten once built (below).

## What was built

- `src/proc_group/exact.rs`: `Exact` (`boot_id`, `start_ticks`,
  `start_us`), the rule (`same`), the boot check (`other_boot`) and the
  order of a survivor (`no_earlier`). `boot_id` is a `uuid::Uuid`, so
  `uuid`'s `serde` feature is on. macOS reads no boot id.
- `proc_group::read_of` reads seconds and the exact start in one read;
  `saved_exactly`, `judge_exactly` and `left_of_exactly` apply them;
  `saved`, `judge` and `left_of` are the seconds-only forms the older
  tests pin. A Linux process's ticks are read even where #1697's boot start
  can't be kept, so its exact start decides there too.
- `JarProcess` carries `exact`, flattened to the three fields;
  `Manifest` carries `process_exact` (`ProcessExact`), flattened to the
  `process_` fields, written from `proc_group::own_exact`.
- A restore that takes a jar back runs its recorded process through
  `jar::confirmed`: one judged the one saved is read afresh, so the next
  save carries the fields; an unconfirmed one is kept as recorded.
- `spyc attach`: `session_spyc` and `gone` carry the exact start, and
  `take_over` compares the client's seconds and exact start for equality.
- The session prune reads a file's `process_` fields beside its `pid`.
- ARCHITECTURE.md's `start-counts-from-a-kept-boot` note and the 3.0
  checklist's Known gaps say what remains: a record without the fields is
  judged by its seconds, and macOS's `left_of` boot check still reads
  `kern.boottime`.
