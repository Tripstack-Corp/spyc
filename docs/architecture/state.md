# Architecture: State

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): what spyc keeps on disk.

## State persistence (XDG)

All persistent state lives under XDG paths (`$XDG_STATE_HOME` or
`~/.local/state/spyc/`):

- `inventory/` — file-backed yank cache; one `<uuid>.json`
  (metadata) + `<uuid>.dat` (content) pair per entry.
- `graveyard/` — soft-delete cache; `<uuid>.json` +
  `<uuid>.tar.zst` pairs, FIFO-pruned at 500 MB into the system trash.
  spyc's own module does that (`src/fs/trash.rs`), as the `trash` crate
  has no maintainer. It only moves things there, and an entry is deleted
  once the trash has it.
- `harpoon/` — per-project pinned lists (`<basename>.<hash>.toml`).
- `boards/` — what agents posted (#817): one `<basename>.<hash>.jsonl` for each
  project, shared by the spycs on it under `changing.lock`. The form of its
  lines, what a later spyc may add to them and how long a post is kept are in
  `src/state/boards.rs`.
- `marks.toml` — vi-style `m{a-z}` marks.
- `history` / `pane_history` — plain-text prompt history files
  (one entry per line).
- `frecency.json` — directory frecency scores for the `J` jump.
- `pager_positions.json` — persisted pager scroll offsets (LRU).
- `sessions/<id>.json` — recovery manifests, written at quit and by the
  debounced autosave: one per spyc process, holding every open project's
  columns (column `a`'s directory included), split, pane and tabs, plus the
  writer's pid and start time (#99). A file without a `version` is a version 1
  session and reads as a manifest with one project. Every path is written as
  its text, with U+FFFD for a byte that isn't UTF-8, and a path that isn't
  UTF-8 also as its exact bytes in `<field>_bytes` beside it, which a reader
  takes over the text and a 3.0 spyc ignores (#1720): no path fails a save.
  An autosave that fails is said once, and the loop wakes to try it again,
  ever more rarely to once a minute, though nothing changes (#2100,
  `app/session/autosave.rs`). One held back while a handover has the session
  is no save either: its change is still unsaved if the session stays.
  Every save syncs the new file before it is renamed over the last and the
  directory after (`private::write_synced`, #2101), so a power cut leaves the
  last save or this one, never an empty file. No save does so on spyc's first
  thread ("Session saves reach the disk in order" and "No save syncs on spyc's
  first thread" in [Sessions](sessions.md)). The other files here are renamed
  into place unsynced.
- `mcp-<pid>.sock` — PID-scoped MCP socket.
- `.spyc-context-<pid>-<project>.json` — the MCP context, one per open
  project (#99): that project's focused column's state and its root,
  which the read tools validate a `root` argument against. It lives here,
  not in the working directory, so its path never moves with the root
  (#523).
- `mcp-<pid>.root` — the root sidecar: the directories that spyc is
  rooted at, one per line and one per open project (each project's
  `start_dir`, which `spyc -r` moves). It is stdio discovery's only
  record of where a spyc is rooted, and it is owner-private, so nothing
  an attacker can plant in a cloned repo takes part. Written at socket
  start, rewritten when a root moves, removed on cleanup; a crashed
  spyc's is swept at the next start.
- `mcp-<pid>.token` — what `spyc attach -d` sends that spyc to have the
  session handed over (`mcp::let_go`), only while it runs in no session jar.
  Owner-private, made at socket start, removed on cleanup and swept as the
  sidecar is; the spyc compares with its copy in memory, never this file.
- `mcp-<pid>.restarting` — that spyc is between its images: an upgrade in
  place left it as the old image's socket went, and the new image, which
  keeps the pid, removes it once it answers `spyc/behind`. `spyc attach`
  waits while it is there and the session's jar runs that pid (#2273), so
  a slow restart isn't ended by a clock; the jar tells a spyc that died,
  whose file is swept at the next start.
- `jar-tokens/`, `jar-token-owners/` — each jar's token, and the process
  table of the spyc that wrote it.
- `jar-bin/` — the store of jar binaries.
- `session-names/` — the name a session goes by since its `:name`.
- `boot/` — the first boot time read in each boot, which starts count from.
- `edits/` — editors' private copies of archive members.
- `events/`, `stderr/`, `crash/` — the event logs, each run's own stderr,
  and the crash reports.
- `spyc-debug-<ts>.log` — `spyc_debug!` output, readable by its owner
  alone; spyc prints its path at startup.

Configuration lives at `~/.spycrc.toml` (user), `<cwd>/.spycrc.toml`
(the repo's, wins) and `$XDG_CONFIG_HOME/spyc/projects/<label>.toml`
(the user's for one project, matched by its `home` key, wins over
both; `config::project_file`). All are watched for live reload, which waits for
two looks at the files that agree (`app::config::settle`) and reads
nothing that the launch or the last reload had already read.
`spyc --print-config` prints a fully-commented default template,
and never writes a file: a `>` onto an existing config would empty it.

The repo's file is **untrusted** (spyc is routinely pointed at
hostile content): its cosmetic/behavioural settings and plain
rebindings are honoured, but *executing* keymap bindings (`unix`
shell commands, `jump`), `[prompts]` and the `[clipboard] command` a
yank runs are dropped — those take effect only from the user's own
files, which live in directories no repo writes to — and a scan
pattern's `url` is kept only when it opens an http(s) page.
Started in `$HOME`, the project file is the user file, read once and
trusted. `[pane]` startup tabs spawn their commands at launch
with no keypress, so a project file's list is held apart
(`pane.project_tabs`) and opens only after the user approves that exact
list (`state::tab_consent`, `app::startup_tabs`); an edited list asks
again. A malformed project list is a warning, not an error, because an
error would skip the rest of the project file. A project file that can't
load is skipped whole, with a warning: it merges into a copy of the config,
kept only if all of it loads, so it can't take the user file with it or leave
half of itself behind. `^R` reload re-reads each
open project's file from its **start directory**, never the browsed one, so
browsing into a hostile tree can't load its rc.

Startup runs a health check that validates inventory / marks /
sessions / graveyard, cleans up orphaned files, and warns on
corrupt JSON.

## Startup-tab consent binds to content

<!-- SPYC-TRAP: startup-tab-consent-content -->
A project `.spycrc.toml`'s startup tabs run only once the user approves
them, and `state::tab_consent` records that approval against the list
itself, not against the project. It stores each tab's `command` and `cwd`,
in order (`Identity`, built by `identity`), and `consent_for` answers
`Allowed` only while the declared list still equals the recorded one. So a
`git pull` that edits the rc raises the prompt again instead of running
the new commands under an old yes, the way `direnv` re-blocks an edited
`.envrc`. `label` is left out on purpose: it changes only what the tab bar
shows.

Load-bearing because the failure is silent. Suppose a `PaneTabConfig`
field is added that changes what runs (an env map, a shell override,
arguments split out of `command`) without also being added to `Identity`.
An approval of one list then covers every list that differs only in that
field. Nothing crashes, and no test fails unless one pins the new field;
`any_change_to_what_runs_asks_again` is the test to extend.
