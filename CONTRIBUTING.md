# Contributing to spyc

Thanks for your interest in contributing. This document covers the
workflow, standards, and conventions for the project.

## Getting started

```sh
git clone git@github.com:Tripstack-Corp/spyc.git
cd spyc
make doctor         # check prerequisites (rustc, cargo, zig, etc.)
make install-hooks  # pre-commit hook — see below
cargo build         # dev build
cargo test          # run all tests
```

**Install the pre-commit hook.** It runs `make check` before each commit, and
it does one thing nothing else can: it `unset`s git's redirect environment
(`GIT_DIR` and friends) before the gate runs, so every tool the gate invokes is
covered — not just spyc's own git calls. Skipping that once cost a multi-day
investigation, after `cargo-deny`'s advisory-db refresh inherited `GIT_DIR` from
the hook and hard-reset the branch under it.

Re-run `make install-hooks` whenever the template changes; the installed copy is
a snapshot, not a link. You don't have to track that yourself — `make check`
fails if the two have drifted (`git::commit_hook_is_current`). Bypass a single
commit with `git commit --no-verify`; don't make a habit of it.

See [BUILD.md](BUILD.md) for the full toolchain, build, and
cross-compilation reference, and [INSTALL.md](INSTALL.md) for terminal
and font setup.

## Pull request workflow

We use GitHub pull requests. The target branch is `main`.

1. **Create a feature branch** from `main`:
   ```sh
   git checkout -b feature/short-description
   ```

2. **Make your changes.** Follow the conventions below.

3. **Run the quality gate** before pushing:
   ```sh
   make check    # fmt-check + lint + test
   ```
   All three must pass. Clippy runs with `pedantic` and `nursery`
   lints — warnings are errors in CI. Supply-chain checks
   (`make deny` — cargo-deny advisories/licenses/sources/bans) are
   **not** in `check`: they re-fetch the RUSTSEC DB over the network,
   which is the wrong thing to do on every commit. `audit.yml` owns
   them; run `make deny` by hand if you changed a dependency. If you touched
   `cfg(target_os = "linux")` code, also run `make lint-linux` —
   host clippy compiles that code out. If you touched anything under
   `.github/workflows/`, run `make lint-workflows` (actionlint +
   shellcheck; `brew install actionlint shellcheck`) — CI runs it in
   the lint job. Prose — docs and comments alike — is
   Canadian English (`colour`, `centre`, but `organize`/`analyze`);
   `prose_is_canadian_english` enforces it, and identifiers are exempt.

4. **Push and open a PR** on GitHub:
   ```sh
   git push -u origin feature/short-description
   gh pr create              # or open one from the GitHub UI
   ```
   The PR targets `main` at
   `https://github.com/Tripstack-Corp/spyc/pulls`.

5. **PR title** should be concise (under 70 chars). Use the body for
   details. Format:
   ```
   ## Summary
   - Bullet points of what changed

   ## Test plan
   - How to verify the change
   ```

   **Bug fix PRs** should include relevant debug log output.
   Run `spyc --debug` to reproduce the issue, then attach the
   relevant lines from the `spyc-debug-*.log` file in spyc's state directory
   (the path is printed at startup). After a crash, attach the report from
   `crash/` in that directory, whose path spyc printed.

6. **Merge.** `main` is branch-protected: a PR is required and the CI
   checks (lint + tests) must pass, then **squash-merge** to keep the
   history clean. As a solo-maintained project `main` does not require a
   separate approving review (the maintainer can't approve their own PR);
   external contributions are reviewed by the maintainer before merge.

## Campaigns

A campaign is a run of PRs toward one larger change, planned in slices: the jar's S1 to S6 (#1099) was one. Two rules come from what the pre-3.0 review cost. The jar work landed 195 commits in 15 days that only their authors had read; the review then found 4 highs and 31 mediums ([`SYNTHESIS.md`](docs/archive/review-3.0/SYNTHESIS.md)), and closing them took 86 PRs. Most of those findings were of kinds that a check made while the code was written catches for less than a review at the end.

### A refuter checks each risky PR

Before a PR goes to the owner, someone who didn't write it, usually a fresh subagent with no part in the change, tries to break it against the tree:

- **The red.** It runs the new test at the red commit (with `--include-ignored` if it landed ignored) and sees it fail for the reason the test states, then reverts the fix alone and sees it fail again.
- **Mutations.** It breaks the fix the ways a later edit might (drops a check, flips a condition, skips one site) and sees a test catch each one.
- **Every site.** For a fix to a pattern, it runs the search that found the sites again, checks each one, and breaks the guard left behind to see it fail closed.
- **What else broke.** It reads what the change touches beyond its finding, waits first: a clock may bound a wait, never conclude a fact.

Its verdict goes in the PR body under `## Refuter`: cleared, or each finding with what became of it, fixed on the branch and checked again or filed as an issue the PR names. The author doesn't edit the verdict.

A refuter is required for every PR in a campaign, and for any PR that touches `crates/spyc-jar/`, `src/pane/jar/`, sessions and handovers (`src/state/sessions/`, `src/app/detach.rs`, `src/app/session.rs`, `src/app/session_restore.rs`, `src/app/project_move.rs`, `src/handover_fault.rs`), the `spyc/*` control methods in `src/mcp/`, or the release workflows. Elsewhere it is worth its cost on any fix to a reported finding.

It runs per PR because the author's gate doesn't find these. In the 3.0 remediation, refuters found defects in fixes that were green on both platforms: a connect that spun on the socket-trust fix, a release that dropped the owner's connection before clearing the owner (#1398), a retake that asked a jar again in a tight loop (#1399), and handover fault cases that never checked the jars that stayed put.

A probe of the refuter's that breaks a change becomes a committed test in that change's series, so the break stays checked after the PR merges.

### A campaign builds its test tools first

A campaign's first slice builds the tools its later tests need, before any feature slice relies on them:

- **Fault points.** A debug-only hook that ends the process at a named point after each durable write and each release, a test that runs every point, and a guard that a new write or release gets one: `SPYC_HANDOVER_FAULT` with `tests/handover_faults.rs`, `SPYC_JAR_RESUME_FAULT` and `SPYC_JAR_THREAD_FAULT` are the models.
- **The OS's refusals, as tests.** A thread or process refused (`RLIMIT_NPROC`), descriptors run out, a read interrupted (`EINTR`), a peer gone (`SIGPIPE`), a process stopped and continued. Each gets a test in the slice that first makes such a call.
- **Waits on state.** A test waits for the state a deadline bounds, never a fixed sleep, and a guard like `no_fixed_wait_concludes_a_jar_test` covers the campaign's test files from the first one.
- **Clean test processes.** Every process a test starts ends with its scratch directory, and a child's standard error is kept and printed when the test fails.
- **A loaded run.** The campaign's tests also run under CPU load on both platforms, so a test that passes only on an idle machine is found when it lands. The review's scripts are the starting point: [`mac_load.sh`](https://github.com/Tripstack-Corp/spyc/blob/v3.0.2/docs/drafts/review-3.0/evidence/B/mac_load.sh) runs the tests beside busy loops, and [`load.sh`](https://github.com/Tripstack-Corp/spyc/blob/v3.0.2/docs/drafts/review-3.0/evidence/B/linux/load.sh) runs them beside `stress-ng` on Linux. Both are in the `v3.0.2` tag, and each names the test binaries of the review's own build, so put yours in first.

In 3.0 these tools came during the remediation (slice A and the handover fault tests), after the jar's code had been written without them, and 9 of the 26 issues the remediation filed were tests that failed intermittently, 7 of them under load.

## Code conventions

### Rust style

`cargo fmt` settles layout, and clippy at `pedantic` settles what a machine can check: the `[lints]` tables in `Cargo.toml` and `crates/spyc-vt-sys/Cargo.toml` are the source of truth, with each exception named there. Past them, follow the [Rust Style Guide](https://doc.rust-lang.org/style-guide/), and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/) where they fit an application rather than a library. For a judgement call those leave open, [Google's Rust style guide](https://google.github.io/styleguide/rustguide.html) is the tie-breaker.

**Every `unsafe` block and impl says why it is sound**, in a `// SAFETY:` comment directly above it that names the invariant the code relies on, not what the call does. `clippy::undocumented_unsafe_blocks` checks that the comment is there; review checks that it is true. On an `unsafe impl` the comment goes below any attribute, or clippy doesn't see it. When several blocks lean on the same facts about a type's handles, the type's doc states them once (`GhosttyScreen` is the model) and each block names the ones it uses.

**Production code never calls `.unwrap()`.** `.expect("…")` says why the value is there (`"guarded by is_some check above"`), so a panic names the invariant it broke; when the `None` or `Err` can really happen, handle it instead. A lock whose data survives a panic recovers it rather than panicking (below). Clippy's `unwrap_used` enforces this; `.config/clippy.toml` exempts `#[test]` code, and an integration test whose helpers unwrap opts out at the top of its file.

**The toolchain is pinned, and the minimum supported Rust is the pin.** `rust-toolchain.toml` names an exact release, and `rust-version` in every crate matches it, so clippy's version-aware lints point at every standard-library form the toolchain offers, and nothing newer slips in. Both move together, in one `chore(toolchain)` PR. Take a point release when it lands, since point releases carry miscompilation fixes, and don't fall more than one minor release behind; `rustup check` says what's out. A bump fixes the lints it brings rather than allowing them. A lint that is wrong for spyc is allowed in the `[lints]` tables with its reason and, if it's temporary, the issue that ends it.

Where spyc departs from Google's guide on purpose:

- **A poisoned lock is recovered** (`unwrap_or_else(PoisonError::into_inner)`) where its data stays usable after a panic elsewhere: the pty reader's wake target, the `:setenv` environment overrides, the pane engine the parser worker rebuilds. The guide forbids reaching inside a poisoned mutex; in a TUI, a poison that turns one panicked worker into a dead terminal is the worse failure.
- **Three `catch_unwind`s in spyc**, all for defence in depth, which the guide allows; `[profile.release]` keeps `panic = "unwind"` for them.
  - Around the pane parser's `process` (`src/pane/mod.rs`). A pane's input is untrusted child output, and a panic in the engine costs that pane a blank grid instead of costing the process.
  - At a worker thread's edge, in `app::landing::spawn_worker`. A worker that panics lands as a stopped task, so its feature isn't left busy for the session, and the panic hook leaves the terminal alone for any panic off the UI thread.
  - Around the write that gives a session to another spyc (`src/mcp/protocol/control.rs`), so a panic there is judged by the bytes that went.

  `spyc-jar` has its own, around an upgrade's threads and a new image's resume.

### Action dispatch

Every user-visible feature maps to an `Action` enum variant in
`src/keymap/action.rs`. The flow:

1. Add a variant to `Action` with a doc comment.
2. Add a `describe()` entry (used in the help overlay).
3. Wire the keybinding in `src/keymap/resolver/mod.rs`.
4. Handle it in the matching `src/app/` child module — or, for the
   pure-domain half, in `AppState::apply` (`src/app/state/apply.rs`).

`:`-commands are `COMMAND_TABLE` entries (`src/app/command_table.rs`);
each entry carries its handler, so a registered command with no
handler is a compile error. Side effects are `Effect` variants
(`src/app/effect.rs`) returned as data — handlers never touch the OS
directly. `AGENTS.md` is the full architectural contract (MVU
invariants + conventions); read it before adding behaviour.

### File size

No `.rs` file over 1,000 lines of non-test code, or 3,000 lines in
all. When a file grows, extract a cohesive child/sibling module —
verbatim relocation, behaviour-identical. Tests get the larger
allowance because they are flat lists of independent cases; past it,
split them by theme.

`src/size_guard.rs` enforces both limits as a ratchet: a file that was
over a limit when the guard landed is pinned at its length then and may
only shrink. If you hit it, extract a module; don't raise the pin. A
new pin needs a solid reason in the PR (a module root holding its own
core type definitions qualifies; a pile of helpers does not).
`app/mod.rs` keeps its own tighter ceiling
(`app::mod_tests::guard_tests::mod_rs_stays_decomposed`).

### Function length

No function over 100 lines of code: the body's lines that hold code,
so blank lines and comments are free. That is clippy's
`too_many_lines` count at its default threshold, and test code is
exempt. When a function grows, extract a cohesive helper; a long
`match` usually splits into one function per arm group.

`src/fn_size_guard.rs` enforces it the same way `size_guard.rs`
enforces file size: the functions that were over the limit when it
landed are pinned by name (`path::Type::fn`) and may only shrink. If
you rename or move a pinned function, move its pin with it.

### Error handling

- **Never crash on user actions.** Navigation into an unreadable
  directory, failed git commands, missing files — flash an error
  and stay put.
- Use `flash_error()` for user-facing errors, not `?` propagation
  from key handlers.
- `anyhow::Result` is fine for startup and teardown where crashing
  is acceptable.

**A flashed error carries its CAUSE.** anyhow's plain `{e}` prints only the outermost context and drops everything beneath — that's how a macOS privacy denial reached a user as the unactionable `chdir: reading directory <path>`. Use `{e:#}` (the alternate form renders the whole `source()` chain; harmless for a plain `io::Error`, whose Display ignores the flag). Pair it with context AT the failure site — a bare `?` on an fs call yields "No such file or directory" naming no path. Guard: `flashed_errors_render_their_whole_chain`.

### Repaint strategy

Use the one-shot `needs_full_repaint` flag when closing overlays,
pagers, or anything that leaves ratatui's diff buffer stale. Do NOT
use `terminal.clear()` per frame.

### Pane I/O

- Keys go through `input::encode_key()`, which takes the child's DECCKM state
  (`Pane::application_cursor`) so cursor keys use the form that child asked for.
- Raw bytes use `pane.send_bytes()`.
- Paste uses bracketed paste: `\x1b[200~`...`\x1b[201~`.
- Resize checks `last_size` to avoid redundant ioctl/SIGWINCH.

**Pane I/O:** keys via `input::encode_key(ev, app_cursor)` — the mode arg is the child's DECCKM (`Pane::application_cursor`), so unmodified arrows/Home/End go out as SS3 (`ESC O A`) to a child that asked for application cursor keys and CSI to everyone else; modified arrows stay CSI in both. Raw bytes via `pane.send_bytes()`, paste wrapped in `\x1b[200~`…`\x1b[201~`. Prefix `^a` (`^w` alias); `^a ↓` sends a literal `^a` to the child. Panes `exec` the command (`PtySpec.exec_replace` → `$SHELL -i -c 'exec <cmd>'`, no job-control wrapper shell; a line of several commands runs as typed, its shell the parent), so on any **non-shell** tab `^z` toggles a spyc-managed suspend — `Effect::SignalPane` sends `SIGSTOP`/`SIGCONT` to the pty foreground group (the child), `TabInfo.suspended` → 💤. `SIGSTOP` not `SIGTSTP` (Claude catches `SIGTSTP` → its self-suspend handler trips the macOS false-exit `exited 146`); `exec` so no wrapper reclaims the tty on resume. Pure decision `pane_suspend_key_action`, gated on `shell::command_is_shell`: only a shell tab forwards `^z`, so its own job control still backgrounds a foreground job — a raw-mode TUI has `ISIG` off and would just discard the byte (captures/tasks keep the wrapper — no `exec`). The whole invocation policy is one pure fn, `shell::pane_invocation`: it also drops the wrapper's `-i` when the pane command is *itself* an rc-sourcing shell (`^a c` → `zsh`), because `exec` preserves the pid and a second rc pass collides with rc state keyed on it — SPYC-TRAP `pane-shell-rc-double-source`.

### Performance

- Don't call `std::env::var()` in hot paths (render loop, drain
  loop). Cache at construction time.
- Skip redundant work: check if values changed before updating
  (e.g., pty resize).
- Pager and list view only build visible slices, not the full
  content.

To show what a performance change gains, run `cargo run --release --example perf_probe [NAME…]` before it and after, five times each on the same machine, and put both in the PR body. The example's doc says which folders it wants set; a new hot path gets a scenario in `src/perf.rs`, or in `src/app/run/perf.rs` if it needs an `App`. No test judges by time: it counts what the change saves.

### Prose

**Prose is Canadian English** — `colour`, `centre`, `defence`, `travelled`, `honoured`, `grey` — but with the American `-ize`/`-yze` endings kept (`organize`, `analyze`, never `organise`). That combination is what makes it Canadian rather than British, and `-ise` is wrong here in both directions. It governs **prose only**: markdown body text and comment bodies. Code is whatever upstream named it, so `Color::Rgb`, `color_depth.rs`, `--color` and `$COLORTERM=truecolor` all stay exactly as they are. Guard: `prose_is_canadian_english` (`src/style_guard.rs`), which skips code spans, fences, blockquotes (verbatim quotes), table rows and HTML attribute values — `<p align="center">` has one legal spelling. Two words are deliberately not policed because a machine can't call them: `meter` (a gauge is a meter, only the SI unit is a metre) and the `licence`/`license`, `practice`/`practise` noun-verb splits. Exempt wholesale: `CHANGELOG.md` (git-cliff regenerates it from commit subjects), `CODE_OF_CONDUCT.md` (a vendored canonical document, worth more recognizable than house-styled) and `docs/archive/` (an archive records what was written when; re-spelling one rewrites history). **Backticks are the contract**: the guard skips code spans, so a *bare* code identifier in prose is outside its reach entirely — config keys, flags, env vars, file names and API items wear backticks in prose, always. That is not decoration. The sweep that installed this rule read a bare `[colors]` as prose, Canadianized it, and shipped a comment naming a config section that does not exist, while the same token three files away survived untouched because it was in backticks. Which is the general shape, and this was its third instance: **a checker derived from the transformer's own model inherits that model's blind spots**, so the two agreeing is not evidence — see `binds_after` in `src/style_guard.rs` for the sentence-final period that escaped both.

**No serial comma unless clarity needs it.** Write "tabs, panes and worktrees", not "tabs, panes, and worktrees". Keep the comma before the last `and` or `or` where the list could be misread without it, or to stress the last item. This follows the Government of Canada's [Writing Tips Plus](https://our-languages.canada.ca/en/writing-tips-plus/coordinate-elements-serial-commas). No guard checks it, since a machine can't tell when a list is unclear; fix an older line when you edit it, not in a sweep.

**Comments state what IS, not what's planned.** No "for now" / "until X lands" / "with the Y PR" — they rot into lies. A comment earns its place by explaining a non-obvious decision/invariant/gotcha; never narrate what the code says, never commit reasoning-in-progress. Guard: `comments_carry_no_reasoning_leakage` covers the reasoning-in-progress half plus the literal "for now"; the other temporal shapes are convention only, because no needle separates them from legitimate prose about when a value settles.

**A comment is written for a reader who wasn't there**, and a test's doc comment is one. It says what the code does and why, and points to an issue or PR (`#NNNN`), a `SPYC-TRAP` slug or a doc section. It names no private label (a finding's `D2`, a stage's `S4`, "slice X", "wave 2", "Phase 3c") and tells no review history ("the refuter on…", "the owner's ruling", "round 3"): a label that stands for an issue becomes its number, and one that stands for nothing goes, the comment stating the reason itself. The jar's requirements and decisions, which `docs/JAR_PROTOCOL.md` leads to, are the one set of labels a reader can look up, so a comment may cite one with that page: `JAR_PROTOCOL.md` R21, or `JAR_PROTOCOL.md`, decision M. The page has to be named, since a bare `R2` or `R5` has also meant a refuter's finding here. Guard: `comment_label_guard`, over `src/`, `crates/`, `tests/`, `spikes/` and `scripts/`, with no list of exceptions. A real name shaped like a label (`X11`, `F10`) goes in backticks, or in the guard's `REAL_NAMES` with what it is.

**Plain language, for the pages a user reads**: README, INSTALL, FEATURES, CONFIGURATION, `docs/ABOUT.md`, `docs/TOUR.md`, `docs/KEYBINDINGS.md`, `docs/features/` and `docs/config/`. Part of this comes from the advice in CAN-ASC-3.1:2025, Canada's plain language standard (<https://accessible.canada.ca>). We follow some of it and don't claim to conform to it, or to ISO 24495-1.

- Open with what the reader wants to do. What happens seldom goes near the end.
- Give each idea a sentence of its own, and mostly say who does what: "spyc asks", not "a question is shown".
- Call a thing by one name all the way through. [`docs/GLOSSARY.md`](docs/GLOSSARY.md) has spyc's names.
- Explain a special word where the page first uses it.
- Put a short heading on each task. Go no deeper than `###`.
- Make a series a list, and keep each item to a sentence or two. A longer item needs a heading.
- Use few parentheses, dashes and semicolons. Often a second sentence does the job.
- Copy keys, commands, settings and messages exactly.
- Before you rewrite a page, list its facts. Afterwards find each one in the new page, and check it against the code.
- Read the result as someone who has never used the feature. There is no limit on sentence length and no readability score, because a page can meet either and still not help its reader.

### Messages

What spyc says on the status line, in a pop-up or in a tab is for the person at the keyboard.

- Say what happened, in words a person would use. If they can do something about it, say what.
- Leave out why spyc works that way, how it works inside, what it left alone and what will happen by itself. Keep a warning that work could be lost or that a program may still run.
- A message with nothing lost and nothing to do goes to the debug log.
- Call things by [`docs/GLOSSARY.md`](docs/GLOSSARY.md)'s names. The pane is the area at the bottom, and a tab is one program in it. Write "folder", and "directory" only where a name or a setting has it.
- For a failure write "couldn't", then what, a colon and why: `couldn't copy notes.txt: no space left`.
- Join what happened and what to do with a semicolon, and put a key in brackets: `no tab is open (^a c opens one)`. Use no dash.
- Write a real plural: `1 file`, `3 files` (`crate::words::counted`), never `file(s)`.
- End a question in `[y/N]`. Use `[Y/n]`, where Enter means yes, only when nothing is lost by it or `n` loses work and the question says so.
- The status line and errors start in lower case and have no full stop. A pop-up and a tab's own screen use whole sentences.

A message that changes takes its tests and the pages that quote it along. Some tests quote one with its spaces taken out, so look for that too. Guard: `messages_keep_the_simple_rules` (`src/message_guard.rs`), for plurals, questions, dashes, chords and spelling.

### Guards and tests

**Test the requirement, not the implementation** (charter: `docs/archive/TESTING_STRATEGY.md`): start from an invariant, add negative tests, reach for `proptest` on wide input spaces, and generate edge-case *data* (not assertions) with AI. Decouple assertions from struct layout — assert intent via the test-only matchers in `effect.rs` (`fx.change_dir()`, …), the single place that destructures (with `..`).

**A clock may bound a test's wait, never conclude it.** A test that waits for a state polls it through `crate::patience` (an integration test includes `src/patience.rs`) or waits on an event: a wait that runs long says so, and fails only at a 120 s hang guard whose message says it is a guard, not a verdict. A loaded machine slows what a test waits for; it doesn't make it wrong. A bound the code under test promises (an upgrade's `UPGRADE_AT_MOST`) stays a bound. Guard: `deadline_guard`, a ratchet on clock readings (`Instant::now()`, `.elapsed()`) in test code. On a macOS CI runner a hang guard samples the test's stacks before it fails, so each one calls `spyc_jar::patience::install_hang_sampler();` before its wait, in a block its message is inside, and says "hang guard, not a verdict" in one string (guard: `hang_sampler_guard`, which pins their number).

**A test writes a program it starts, and starts a process, through the lock in `src/fork_lock.rs` (`crate::fork_lock` in the library, included by each integration test).** Linux refuses to `exec` a file any process holds open for writing, and a process another test's thread forks while a test copies or writes a program holds it open too: the start fails with `ETXTBSY`, and a start that closes descriptors before its `exec` reads that as a program that started and died (#1883, #1891). An integration test names a program by its full path, which `fork_lock`'s `tool` finds: macOS makes a process for each directory of `PATH` it looks for a bare name in, and those that find nothing keep a copy of every descriptor for a moment after the start has returned (#2561). A test hands its path, bytes or command to `write_file`, `append_file`, `write_program`, `copy_program`, `spawn_on` or `Fork`'s `fork_spawn`, `fork_status` and `fork_output`, never a closure: each argument is made before the lock is taken, and nothing but the write or the start runs while it is held, so no lock order can invert (a stand-in that named this build's jar while writing waited for ever on a thread that held the jar's lock and waited to fork, #1891). In the library each start spyc makes goes through `fork_lock::forking(|| command.spawn())` with the command built first, since an integration test runs that code in its own process (`spyc::remote`'s `ssh`) and its forks count as the test's, and its store's copy of the jar through `fork_lock::writing`. A test opens a terminal with `openpty_unforked`: portable-pty marks one close-on-exec a moment after opening it, and a program started in that moment keeps it for its life, so whoever reads the terminal waits for an end that never comes. On macOS each start also waits for the one before it: std marks a pipe close-on-exec a moment after making it, and a jar started in that moment held the pipe another test's start was waiting on. A start returns a moment before its program has let go of its copies of the test's descriptors, so a test that goes on as if an end it closed is gone closes it with `close_unforked`, which asks the other end, or ends a connection with `hang_up`. Guard: `test_programs_guard`.

**A test starts no real agent.** In every test process `claude`, `codex`, `agy` and `zot` are `tests/no-agents/bin`'s, which start nothing and exit 97: cargo starts a test binary through `scripts/test-runner.sh` (`runner` in `.cargo/config.toml`), which puts that folder first on `PATH`, and `src/no_agents.rs`, part of `fork_lock`, puts it into each `PATH` a test gives a tab or a program it starts. A test binary run by hand goes through the script too, or its first start fails. The script knows one by its name and can't see it behind a debugger's, so attach the debugger to a test that runs. A test that wants an agent writes a stand-in in a folder of its own, which is found first. One that starts an agent all the same fails at its next look in a `patience` wait, with its name and the agent's command line, and one with no wait left fails the run as its test binary ends. Two ways round it are left: an agent named by its full path, and a shell whose start-up files set `PATH` themselves. zsh's are the tests' own (`ZDOTDIR`), so give a login or interactive bash a `HOME` of the test's. A new agent in `REGISTRY` needs a link in `tests/no-agents/bin`. Guard: `no_agents_guard`.

**A test's program ends when its terminal does.** A test can die without its drops running, and a program left on a dead terminal runs on: on macOS `/bin/sh` is bash 3.2, whose `printf` to a dead terminal fails and keeps the bytes, so a loop printing there grows until the machine stops. Every program a test runs in a jar or a pane, and every stand-in it starts a jar through, that loops, waits, floods or ignores the hangup is named in `crate::test_programs` (an integration test includes `src/test_programs.rs`); a single command (`cat`, `exec cat`, `sleep 1000`) stays in its test. Each program there has a cap, ending on its own within five minutes whatever its terminal does (`test_programs::CAP_JOB`, or a loop counted to it), checks its writes (every `echo` and `printf` is followed by `|| exit 1`), and never waits busily; a look at its terminal (`[ -t 0 ]`) is extra, never what ends it, since macOS passes it while the terminal's session leader lives. A stand-in also gives up once its test's process has gone. `tests/jar_process/programs.rs` runs each on a terminal whose other end is closed, and on a live one with a two-second cap. Guard: `test_program_guard`, which checks every write, keeps single commands out of the module and finds a shell loop in a string in test code anywhere else. A harness that holds a jar it started ends it through `test_jars::end_jar` when dropped, a panic's unwinding included: that ends every process group the jar's children lead, so a program that ignores the hangup goes too, its pid learned or not. A test's remote host (`tests/common/ssh_host.rs`) has an `XDG_RUNTIME_DIR` of its own and ends every jar in it the same way (`test_jars::end_jars_in`), and one whose far side names another folder, as macOS's `sshd` names the user's `TMPDIR`, refuses to start: the user's own jars are there. And the run fails, naming the test, when a program a test ran in a tab, or a member of its group, still runs once the test binary has ended: `PtyHost::spawn` notes each (`src/test_noted.rs`), and `scripts/test-runner.sh` looks for those pids alone and signals none. A test that starts a job in a group of its own notes it with `test_noted::note` and ends it. A test killed outright runs no drop, so every jar a test starts, itself or through a spyc, carries `SPYC_JAR_TEST_LIFELINE` (`test_jars::tie`, and a `#[cfg(test)]` line where spyc starts a jar): it names a FIFO the test process holds open while it lives, and a debug build's jar ends its program and goes once nothing does. A test whose jar must outlive it leaves the variable off, or empty. A jar whose FIFO it can't open, or that nothing held when it looked, ends at once. The variable goes after any `env_clear`, which would drop it (guard: `lifeline_guard`). And no test process starts a jar or a program before it holds the Mac's one-run slot (`test_jars::take_slot`, which `tie`, the lifeline and a `#[cfg(test)]` line in `PtyHost::spawn` call, and `App::test_app` and `TestDir::new` before them, so a test never waits for it inside a wait with a hang guard): a `flock` on `$HOME/.cache/spyc/mac-slot.lock`, as `heavy.sh` takes it, held while the process lives, unless `SPYC_TEST_SLOT_FD` says the run holds it already or a test process it descends from holds it.

**A test of what a tab does runs it in a stand-in jar**: `App::test_app_in_jars`, then `open_landed_tab_in`. The program is real and spyc's side of the connection is the one a user's tab has, with no `spyc-jar` to build or start (`src/pane/jar/stand_in_tests.rs` says what a stand-in leaves out). A test of a jar itself, of taking a tab back or of an upgrade uses the built `spyc-jar` (`jar::test_dir::built_jar`). `App::test_app` alone has no place for a jar, so a tab or a capture started there runs nothing. What a spyc before 3.1 left running outside a jar is made by `App::open_tab_outside_a_jar`.

**A test is evidence only once you've watched it fail.** Break what it covers, confirm it reports, put it back. Green proves nothing about code a test never reaches: the pre-2.1 review recorded two findings closed while they were still live — one fixed at two of its three named sites, one adding a bounded function no caller used. **A finding naming N sites is closed when N are fixed**, and when the fix is a helper, pin the *call site* too (`every_declared_size_allocation_is_capped` is that shape). **A differential comparison must normalize both sides through one function** — an instrument that shares the subject's model inherits its blind spots: the VT-engine spike's `adapter_probe` skipped wide continuation cells on the engine side and not on the buffer side, and reported a correct rendering as a defect that reached a decisions-log entry and two issues before the probe itself was checked.

**A new Claude Code's records are recorded, not written by hand.** `scripts/record-claude-fixtures` runs the `claude` on your `PATH` through ten situations and writes `tests/fixtures/claude@<version>/`, cleaned; `harness_tests::claude_fixtures` runs each version through the HUD, dot and transcript readers, and `claude_fixture_guard` refuses anything of a real person or machine. How to, and what the fixtures don't show: `tests/fixtures/claude.md`.

**A source-scan guard splits production from tests via `guard_support::production_half`** — never `split("#[cfg(test)]")`. That shortcut fails open twice: a comment *mentioning* the attribute truncates the scan (it read `render/mod.rs` as 22 production lines of 827), and a mid-file `#[cfg(test)] mod x;` hides everything after it (90% of `git/worktree.rs`). A guard that silently checks nothing is worse than no guard.

### Random orders

`src/app/harness_tests/never_twice/random_orders.rs` plays a tab's moves in random orders over the real `App`, real jars and stand-in programs: opened, typed at, pasted into, stopped, restarted, moved to a task and back, its project closed and reopened, detached, upgraded, moved to another spyc and back, and spyc, the jar or the program killed in between. After each move it checks what must always hold, a function each in `random_orders/promises.rs` naming its page: one program a tab at most, no program nothing names, nothing the user ended started again, what was typed read once or its loss said, a tab's words true and the same tabs after a restore.

`make test` plays forty fixed orders. `make random-orders` plays many: `ORDERS=20000`, `FROM=N` the first seed, `AT_ONCE=10` side by side, `LONG=14` moves each. A change to how a tab starts, ends, is saved or is handed over runs a few thousand. An order that breaks a promise is cut to the moves it needs and printed as a line to paste into a test, `holds(&[Open, Hold, Lapse])`: it lands as the fault's own test, red first.

A notice that input may be lost excuses only what was on its way to a jar just then, and one about nothing is a promise broken. On macOS a stopped program outlives its killed jar, as a hangup wakes none there: the run says how many did.

A new move goes in `moves.rs` (its name and weight), `world.rs` (`can`: when a user could make it) and `making.rs` (the key's or the command's own entry into the `App`). A promise is checked once spyc has seen what happened, never after a time.

## Keep docs in sync

When your change affects user-visible behaviour, keybindings, or
project status, update **all** of:

- `docs/features/` — what the app does, one page per area; `FEATURES.md` is
  their overview, so touch its summary when an area changes
- `ROADMAP.md` — strategy/direction only; file or close a **GitHub Issue** for per-item work
- `AGENTS.md` — only a new module's index line or a new rule; a feature's detail
  goes in its `docs/features/` page, and `agents_md_stays_slim` caps the file
- `docs/KEYBINDINGS.md` — the full keymap reference (mirrors the `?` overlay)
- `src/ui/help.rs` — the `?` help overlay
- `docs/assets/presentation.html` — stats and feature lists (if significant)

This is a hard requirement, not a nice-to-have. Stale docs are bugs.

A user page (`docs/features/`, `docs/config/`) says what a user sees and
does. How it works belongs in the module's `//!` doc or `ARCHITECTURE.md`,
where the people changing it look. A new page gets a summary and a link in
its hub (`FEATURES.md` or `CONFIGURATION.md`), every `:` command is named on
a user page, every default key binding is in `docs/KEYBINDINGS.md` and the
`?` overlay (`src/ui/help.rs`), and both hubs have a size cap; guards check
all four.

Moving or splitting a doc? `every_relative_markdown_link_resolves`
(`src/link_guard.rs`) fails on any relative link or `#anchor` left
pointing at nothing, and `every_section_reference_resolves` does the same
for a prose reference to a section (`docs/architecture/mcp.md → "MCP server"`,
`RELEASE_ENGINEERING.md §8`), as long as the section's name is in quotes.

The other guards on documents: hub links (`every_feature_and_config_page_is_linked_from_its_hub`), `:` commands (`every_command_is_documented_for_users`), default key bindings in `docs/KEYBINDINGS.md` and the `?` overlay (`every_default_binding_is_in_the_keymap_reference`, `every_default_binding_is_in_the_help_overlay`), module docs (`every_module_opens_with_a_module_doc`) and hub size (`hub_pages_stay_overviews`).

## Versioning

We use [SemVer](https://semver.org/). The version lives in
`Cargo.toml`.

- **Patch** (2.0.1): bug fixes, doc updates, minor polish
- **Minor** (2.1.0): new features, new keybindings, new milestones
- **Major** (3.0.0): breaking changes to config, state files, or
  the command surface

**Don't bump the version in your PR.** `main` is the CURRENT stream
(FreeBSD's `-CURRENT`; see `docs/RELEASE_ENGINEERING.md`) and carries the
*next* minor with a `-CURRENT` suffix — e.g. `2.1.0-CURRENT` while 2.1 is
in development. It stays there for the whole cycle: the release PR is
what strips the suffix down to `2.1.0`. The one exception is a release
candidate's soak, when `main` carries the rc's version (`2.1.0-rc.1`), set
by the rc's own release PR.

So a feature PR touches no version line at all. Two things follow:

- You can tell a dev build from a release at a glance — `spyc --version`
  prints `2.1.0-CURRENT (<sha>)`, and the SHA identifies the exact build,
  which is what per-PR bumps used to be for.
- Concurrent PRs can no longer collide on the version line (see
  *Merge-train conflicts* below).

## Commit messages

Conventional commits, enforced by use: since v1.57.0 the
`CHANGELOG.md` is git-cliff-generated from the commit history
(config in `.config/cliff.toml`), so **the commit subject IS the changelog
entry**. Format:

```
type(scope): subject — the literal changelog line

Optional body. Focus on the "why" not the "what".

Co-Authored-By: Claude <noreply@anthropic.com>
```

- `type` picks the section: `feat:` → Features, `fix:` → Bug Fixes,
  `refactor:`/`perf:`/`docs:`/`build:` → theirs.
- The subject must cover the *actual* diff scope, not just its
  headline.
- **Under squash merge the PR title becomes that subject**, and
  `split_commits = false` means the body is never parsed — so
  extra well-typed commits inside a PR shape the git log, not the
  changelog. A category-spanning PR gets one section: split it into
  a PR per type when both halves are worth finding.
- Preview the pending section with `make changelog`; cut a release
  with `make release-prep` then `make release-tag` (see
  `docs/RELEASE_ENGINEERING.md` § The release cycle).
- Include the `Co-Authored-By` trailer when Claude Code contributed.

**Commit subject = actual scope, not its caption.** A commit touching a feature + a version bump says both (`feat: agy agent + bump cargo-deny`). The body holds the long form. **It must be a conventional `type(scope): subject`** — `filter_unconventional` drops anything else, so an untyped subject silently vanishes from the CHANGELOG and can't be fixed after a squash-merge (see `.config/cliff.toml`'s retro-typing preprocessors for the cleanup that costs).

**`CHANGELOG.md` is git-cliff-generated** (config `.config/cliff.toml`, whose `header` it must open with exactly): the section comes from the commit *type*, the line from `scope: subject` — so **the commit message _is_ the changelog entry**. Under squash merge that message is the **PR title**, and `split_commits = false` means the body is never parsed: well-typed commits *inside* a PR reach the log, not the changelog. A category-spanning PR therefore gets ONE section — split it into a PR per type, or accept that the title is what ships (#434 buried a `feat(mouse)` under `fix(graveyard)` this way). Releases before 2.0.0 are frozen in `docs/changelog/1.x.md` (v1.56.0 and earlier hand-written, left verbatim). Preview with `make changelog`; release in two steps — `make release-prep VERSION=x.y.z` on a release branch, then `make release-tag VERSION=x.y.z` on `main` once that PR merged. An rc takes the same two steps with `VERSION=x.y.z-rc.N` and gets no CHANGELOG section: `tag_pattern` matches stable tags only, so the final section covers the whole cycle.

## Merging a PR

**Squash on merge** (`gh pr merge <N> --squash`) — `main`'s log becomes one commit per shipped shape.

**Merging straight after `gh pr update-branch` races the checks.** The update pushes a new head, which re-triggers CI; merge before GitHub has registered the new runs and it refuses with `2 of 2 required status checks are expected`. Branch protection requires up-to-date *and* green, so a sequence of PRs hits this on every one after the first. **Gate on `mergeStateStatus`, never on the check list** — it is what GitHub's own merge button reads, folding up-to-date and green into one answer:

```sh
for _ in 1 2 3 4 5 6 7 8; do
  st=$(gh pr view <N> --json mergeStateStatus --jq .mergeStateStatus)
  case "$st" in
    CLEAN)           gh pr merge <N> --squash && break ;;
    BEHIND)          gh pr update-branch <N>; sleep 15 ;;
    BLOCKED|UNKNOWN|UNSTABLE) sleep 30 ;;   # checks running, or still computing
    *)               echo "stopping on $st"; break ;;   # DIRTY = conflicts
  esac
done
```

No `--delete-branch`: the repo's `delete_branch_on_merge` already removes the remote branch, and the flag also deletes the *local* one — after #497 and #503 the worktree was gone along with it before `remove_worktree` could run. Tear down with `remove_worktree`, which keeps a squash-merged branch's ref (its commit isn't an ancestor of the squash), then `git branch -D <branch>` once every file the branch touched matches `main`:

```sh
git diff -z --name-only $(git merge-base <branch> main) <branch> |
  xargs -0 git diff --stat <branch> main --   # empty == landed
```

Scoped to the branch's own files, because a whole-tree `git diff <branch> main` is never empty after the loop ran `gh pr update-branch`: the local ref lacks what that merged in (#511 showed 37 files for a 5-file PR). NUL-separated, because some tracked paths contain spaces and an unquoted list silently drops them — as does collecting the list in a zsh variable first, which zsh passes as one argument that matches nothing.

Bound the loop: `BLOCKED` covers *running* and *failed* alike, so an unbounded wait spins forever on a red PR. `gh pr checks` has three fail-open shapes and all three have shipped here — an empty list (`all` over nothing is `true`, reported as `no checks reported on the branch`), a truncated list, and the one that beat the guard against those two on both PRs of the #467-#469 train: the **previous** head's checks, still reported and still green. A check list says what you know about some commit; `mergeStateStatus` says whether this PR may merge now.

Resolve `<N>` from the head branch (`gh pr view <branch> --json number,headRefName`), never from a guess at the next number: a guessed one merged a dependabot PR nobody had approved. `UNSTABLE` means a check that isn't required is still running or has failed. `Vendored archives` runs for about ten minutes whenever `Makefile` changes, so wait it out rather than merge past it, and look at it if it stays.

**`scripts/ship-pr.sh` runs this whole sequence for a red and fix pair.**
- It rebases both commits onto `origin/main` and runs `make lint` on each before pushing it.
- It opens the red PR, merges it with the loop above, then rebases the fix onto the new `main` and does the same for it. It merges by branch, never by number.
- A check GitHub cancelled without ever assigning a runner is re-run, at most three times.
- `SHIP_LOCAL_MACOS_LINT=1` is the one exception to waiting out `UNSTABLE`. It lets a PR merge when the only check not passing is the macOS lint and its head passed `make lint` on a Mac. Use it only with the owner's OK, while GitHub's macOS runners are out.
- Teardown stays manual.

## Merge-train conflicts

Since `main` sits on a static `-CURRENT` version, no PR touches the
version line and concurrent PRs can't collide on it — the conflict this
section exists for doesn't arise on CURRENT any more.

spyc still ships the git merge driver (`src/merge_driver.rs`) that
resolves it, for release branches where patch bumps resume: it keeps the
higher semver on rebase, so a merge-train rebase only stops on a *real*
conflict. The driver is installed into the repo's git config the first
time you launch spyc in a repo whose `.gitattributes` names it, as spyc's
own does (idempotent); spyc writes no merge driver into any other repo. To
set it up without launching, the `.gitattributes` driver name is
`spyc-semver`. After a driver-assisted rebase, run `cargo build` once so
`Cargo.lock` picks up the resolved version.

Note the driver parses plain `MAJOR.MINOR.PATCH` only. A conflict against
a `-CURRENT` line is declined and surfaces as a real conflict — correct,
because a version-line conflict on CURRENT means something unexpected
happened and wants a human.

## Git traps

**A conflict in `Cargo.lock` is settled by cargo, not by hand.** The lock merges as text (no `merge=ours`: that kept one side's lock whole and dropped the other's entries without a conflict, #1363). When two branches' lock changes overlap, start from `main`'s lock and redo the branch's own change on it with cargo, so neither side's is lost:

1. Take `main`'s side. In a rebase onto `main`, `--ours` is `main` and `--theirs` the branch's commit: `git checkout --ours Cargo.lock`. When merging `main` into the branch, it's the other way round: `git checkout --theirs Cargo.lock`.
2. Redo the branch's own lock change: `cargo update -p <crate>` for a bump the branch made, or `cargo metadata --offline --format-version 1 >/dev/null` after its `Cargo.toml` edits, which adds what the merged manifests need and keeps every version `main` pins.
3. Check it: `git diff main -- Cargo.lock` shows the branch's own change and nothing else, and `cargo build --locked` passes. Then `git add Cargo.lock` and continue.

**Never `git reset FETCH_HEAD`.** A bare `git fetch` writes *every* fetched branch into `FETCH_HEAD`; `reset` consumes only the **first line**, which is alphabetical — and every line is marked `not-for-merge`, which `reset` ignores. In this repo's worktree-per-PR layout that means a session on `feat/x` resets to whatever `ci/…` or `docs/…` branch someone else pushed. Name the ref instead — `git fetch origin <branch> && git reset origin/<branch>` — or use `gh pr update-branch <N>`, which is server-side and races nothing local. (`FETCH_HEAD` is per-worktree, so the file is yours; the *content* is whatever your last bare fetch pulled.)

**A same-shaped but different-cause incident, observed and fixed 2026-08-07:** worktrees were repeatedly reset to an unrelated branch's tip mid-commit, with no one ever having typed the command above. Root cause: `git` exports `GIT_DIR` into every hook's environment, and `GIT_DIR` overrides `-C`. `cargo-deny`'s advisory-db self-update (`git -C ~/.cargo/advisory-dbs/<hash> fetch && git reset --hard FETCH_HEAD`, run by `make check`'s `deny` target from inside the pre-commit hook) inherited it, so the reset silently landed on spyc's own checked-out branch instead of the advisory-db clone it meant to update — the working tree still went to the advisory-db's cwd (a "split-brain" reset), which is why files on disk survived while the branch ref didn't. Same root cause as C9 (#248, which hit the test suite's own scratch-repo git spawns — see `src/git/test_support.rs::git_command` / `GIT_REDIRECT_ENV`). Fixed at the hook boundary (`scripts/git-hooks/pre-commit` unsets the same var list before `exec make check`) so every tool the gate invokes is covered, not just spyc's own git spawns. Re-run `make install-hooks` if your local `.git/hooks/pre-commit` predates this fix.

## CI

GitHub Actions (`.github/workflows/ci.yml`) runs the quality gate on every PR
(fmt + clippy as one job on Linux and another on macOS, tests in parallel) and
adds a coverage gate on merges to `main`. `release.yml` runs it again at a
version tag and publishes nothing until it passes. The macOS lint job exists because
clippy compiles out code behind another OS's `cfg`: Linux CI never sees
`cfg(target_os = "macos")` code, and a Mac never sees `cfg(target_os = "linux")`
code (`make lint-linux` checks that before a push). `make test` runs on macOS too
(`.github/workflows/macos-test.yml`), on every version tag and on a PR that
changes Rust code or a Cargo file: the jar's macOS-only paths are tested
nowhere else in CI. Its check, `Tests macOS (make test)`, reports on every
PR, as skipped on one that changes no Rust, so it can be required. All jobs must pass before merge. CI pins the toolchain via `rust-toolchain.toml`, so it matches your local
`make check`. The Linux tests run as parallel parts of `make test`
(`make test-shard`), and `make test-shards-check` fails if a test is in none of
them or in two. `SHARD=lib` runs the four library parts, `lib-slow`,
`lib-harness`, `lib-app` and `lib-rest`, in one go. A new library test needs an
entry only if it reads the docs or the source: any other falls into one of the
four by its name. `SHARD=programs` runs `programs-sessions` and `programs-rest`,
the tests of the binaries and of `tests/`: a new file there is in `programs-rest`.

**A PR that changes only documentation gets a short run.** Every `.md` outside
`src/`, `tests/` and `fuzz/` counts, and all of `docs/` but its Rust files and
`docs/ABOUT.md`, which is compiled into spyc. CI's `changes` job decides with
`scripts/docs_only.py`, and anything else in the PR, or anything it can't tell,
is the full run. The short run is the lint job, the package check, the scripts'
tests and one part of the Rust tests, `docs`: every test that reads a doc
(`make test-shard SHARD=docs`). So **a test that reads one of the repo's docs
goes in `docs` in `scripts/test-shard.sh`**. On Linux every other part fails if
one of its tests opens a doc, and names the doc.

**The lint job also lints the workflows themselves** (`make lint-workflows`:
actionlint, plus shellcheck over every `run:` block). Worth knowing why that
earns a place in the gate: most workflows here never execute on a PR — `apt.yml`
fires on release, `release.yml` on a tag — so a break in one is invisible until
the moment it matters, and the apt channel deploys to Pages, which has no
rollback. A dependabot bump of `upload-pages-artifact` passed a fully green
check set while silently dropping a file from the published archive (#444).
Invariants no linter can infer — like that action needing
`include-hidden-files: true` — are pinned as guard tests in `src/lib.rs`
instead.

**A linker message fails the macOS link** (`.github/workflows/macos.yml`).
On a PR that changes how spyc builds or links, on every version tag, and when
run by hand, each macOS job links spyc with
`--force-warn linker_messages --force-warn linker_info`, and
`scripts/linker-messages.py --deny` lists everything the linker said in the
job summary. It fails on a message rustc didn't file under `linker_info`
unless an entry in `.github/linker-exceptions.txt` matches it, and on a link it
parsed no linker output from. Apple's `ld` is the only linker in spyc's builds
that has reported anything; on `main` it prints only informational output,
which moves with the SDK and never fails the job. The lints are forced, so a
`linker_messages = "allow"` in `Cargo.toml` hides nothing from the job; don't
add one, and don't edit the job's `RUSTFLAGS`.

The escape is an exceptions entry: a spyc issue number, then a regex searched
in the message as the job summary prints it. An entry without an issue fails
the job. The file starts empty and an entry is deleted when its issue closes.

When a runner image update starts a message, the job fails on every PR at
once, including ones that changed nothing about linking. The job's
`Toolchain` step prints the `ld` and SDK versions. Open an issue quoting the
message from the job summary and naming those versions, then add one entry
for it, matching that message and no wider, in a PR of its own, so the
other PRs can rebase onto it. If the job instead says the log format may have
changed, rustc has changed how it reports linker output (a new note, say),
and the parser in `scripts/linker-messages.py` needs updating, not an
exception.

A silent link is not a clean one either: the vendored archive displaced the C
library's `memset` on Linux without a word from the linker, which is what the
symbol checks in `scripts/test_vendored_archives.py` and
`scripts/check-libsystem-binding.sh` are for.

**Supply chain lives in `.github/workflows/audit.yml`**, not the PR gate: weekly
plus `workflow_dispatch`, running the full `make deny` (advisories, bans,
licenses, sources) against a freshly fetched RUSTSEC DB. It was taken off the PR
path because cargo-deny's network fetch made every commit online-dependent and
has segfaulted mid-run on the runner, failing PRs that touched no dependencies.
The cost of that: a PR adding a banned or wrongly-licensed dependency isn't
caught until the next scheduled run — so **dispatch `audit.yml` after merging a
dependency change**, and before cutting a release.

**New releases wait a week.** `.cargo/config.toml` sets a 7-day minimum publish
age, so a local `cargo update` or `cargo add` passes over a release younger than
that, and Dependabot's `cooldown` holds its bumps as long (security updates
don't wait). A compromised release is usually yanked within days. To take a
fresh release on purpose, `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE=0 cargo update
-p <crate> --precise <version>`. **A dependency no target uses fails `make
lint`** (`[lints.cargo] unused_dependencies = "deny"`); it can't see
`[dev-dependencies]`.

**Never pipe the gate.** `make check 2>&1 | tail -20` reports the *pager's* exit status, so a failed gate reads as green — this shipped a broken `fmt-check` to CI once. A pipeline's status is its last command's in every shell, so no target can fix it: run `make check` unpiped, use `set -o pipefail`, or run **`make check-ci`**, which ends in `=== GATE: PASS ===` / `=== GATE: FAIL ===` so the verdict survives a tail even though the exit code does not. Just above the verdict, `make ignored-tests` counts the ignored tests from the source, `#[ignore]` in Rust and `@unittest.skip(` in `scripts/`, and names the ones landed red (`#[ignore = "red until …"]`, `@unittest.skip("red until …")`), each waiting for the PR that fixes its finding to lift it.

## Cross-compilation

```sh
make doctor           # verify toolchain
make release          # current platform
make dist             # all platforms → dist/
```

The Makefile touches `src/main.rs` before zigbuild to avoid stale
cross-compile caches. See [BUILD.md](BUILD.md) for the full set of
cross-compile and packaging targets (`.deb`, checksums, signing).

## Project structure

```
src/
  app/            — the application layer (MVU): mod.rs is the module
                    root (App/Runtime/ViewState + Message); child
                    modules incl. state/ (the Model), render/,
                    key_dispatch/, pager_handler/, run.rs, effect.rs,
                    command_table.rs
  keymap/         — Action enum, resolver, user keymap DSL
  pane/           — pty subprocess, multi-tab, terminal rendering
  ui/             — list view, pager, status bar, prompt, theme
  fs/             — directory listing, file operations, finder, grep
  state/          — cursor, marks, picks, inventory, history, sessions
  git/            — git facade, 100% in-process gix (no subprocess)
  agent/          — agent profiles (claude/codex/agy/zot)
  mcp/            — MCP server (PID-scoped socket + stdio proxy)
  config/         — TOML config, DSL parser
  shell/          — shell expansion, command execution
  clipboard.rs    — cross-platform clipboard copy
  proc_cwd.rs     — live "cwd of pid N" lookup for the pane divider
  sysinfo.rs      — RSS / PID / thread-count info for the I overlay
  terminal.rs     — terminal setup/teardown
  main.rs         — a shim over `spyc::run()` in lib.rs
```

See `AGENTS.md` for the full per-module index.

## Questions?

Open an issue on GitHub or reach out to Derek Marshall.
