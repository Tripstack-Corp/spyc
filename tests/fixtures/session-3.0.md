# A 3.0 session manifest, as fixtures

`session-3.0-saved.json`, `session-3.0-moved.json`, `session-3.0-kept.json` and
`session-3.0-copy.json` are saved sessions (`<state>/spyc/sessions/<id>.json`,
version 3) that spyc wrote on Linux on 2026-12-21, from `main` at
`f3b0537cc`, built as the tests build it. The manifest's fields and what a
save writes in each were the same on `main` at `7c369548a`, on 2026-12-22.
Nothing in them was written by hand. `src/state/sessions/fixture_3_0_tests.rs` reads them,
and `src/state/sessions/frozen_v3.rs` holds their shapes. Like those shapes,
they are never made again to follow a later build: a later spyc reads them as
they are.

## How they were made

One run, every directory its own under `/tmp`, with fake `claude`, `codex`,
`zot` and a wrapper run as `agy` on `PATH`, each a shell script that marks
its start and waits (`claude` also reports through `spyc --report-status`,
and `codex` writes a rollout). It drove spyc and spyc-jar as the
`handover_faults` tests drive them, through a terminal of its own:

1. spyc A started in a directory whose name isn't UTF-8 (Latin-1 `café`),
   with `[pane] jars = true` and five startup tabs (a shell, `claude`,
   `codex`, the `agy` wrapper, `zot`), and `spyc -c` setting the
   project's home, `:setenv -p`, `:agent hud full` and `:name`.
2. In A: a scope claim from `alpha`'s agent; an `=` filter, a pick and the
   cursor in column `a`; column `b` (`^s n`) with a pick; a `!` capture
   sent to the background; `F9`'s `claude --resume` tab; project `beta`
   with a preview split; project `gamma` opened and closed; project
   `delta` with two `claude` tabs, a scope claim from one and a report
   with a note.
3. `:detach project delta`, A held at its `move.jar-starting` pause point
   while the moved session's file was copied: `session-3.0-moved.json`.
4. A `!` capture left in front, A's last save, then A killed:
   `session-3.0-saved.json`.
5. The jar of `alpha`'s shell tab stopped (`SIGSTOP`), and spyc D's `-r`
   pick of A's session, which kept that tab for a later restore: D's save,
   `session-3.0-kept.json`.
6. A's record made to read as saved on another machine (the
   `process_boot`, `process_place` and `process_host` the take-over tests
   write), and spyc E's `-r` copy (`c`) of it, which left the tabs spyc
   didn't build unstarted for that host: E's save, `session-3.0-copy.json`.

## What was rewritten

One function rewrote what names the machine the run was on, the same way in
all four files: the run's directory to `/tmp/spyc-3.0-fixture`, in every
path's text and in its bytes; each pid to one no process has (`4190001` and
on, one each); each boot id to a placeholder; the pid namespace to
`4026000001`; the host to `fixture-host`. Ids, times, uuids and the rest are
as spyc wrote them.

## What they don't hold

Four fields 3.0 writes that the run couldn't make, each listed with why in
`fixture_3_0_tests.rs`'s `NOT_IN_THE_FIXTURE`: the `start_us` of a jar
and of the saving spyc (read on macOS alone), `process_place` (the
container had no machine id) and `codex_home_unresolved` (the fake codex's
home was learned). The tests set the first two on the saved session as 3.0
writes them, and hold what each means.
