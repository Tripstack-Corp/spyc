# 3.0 release checklist (draft)

The steps from today's `main` to the `v3.0.0` tag. The owner's rule: no `v3.0.0-rc.1` tag until every 3.0.x issue is fixed. The release mechanics themselves are in [`docs/RELEASE_ENGINEERING.md`](../RELEASE_ENGINEERING.md) §5.

## The goal, and how an issue is sorted

**The goal.** Jar protocol version 1 ships in 3.0 stable enough that it doesn't change for a long time, and everything else in 3.0 serves that. spyc can be replaced at any time while its jars run; a released jar can't. So the bar is highest where a 3.0 jar's behaviour is fixed once it's running.

**The sorting rule**, for every open and every new issue. It blocks rc.1 (milestone 3.0.x) if any of these holds:

1. It touches the permanent surface of any process of ours that keeps running across a spyc upgrade and can't be replaced while the user's program runs. That's the jar (anything under "What freezes for good" in [`docs/JAR_PROTOCOL.md`](../JAR_PROTOCOL.md), and what a version-1 jar's own image does: its upgrade, how it starts its program, its lock, its store, its describe keys, its limits), the MCP proxy in a jarred agent, the attach client, and any other such process. For the MCP proxy and the attach client, the permanent surface is what each speaks and to whom, as the inventory below lists it.
2. It gets more expensive after the tag for another reason: a saved format, the first crates.io publish.
3. It can lose or duplicate a user's work.
4. A test fails, and its cause isn't shown:
   - in a test of the jar, the handover, the MCP proxy or the attach client, it blocks rc.1 until its cause is shown and it passes the loaded series;
   - in any other test, it goes to milestone 3.0.0 final, with its cause still owed before the tag.

   A failure whose cause is shown and lies in the test alone goes to 3.0.1.

4a. **The rc.2 test, for the jar's own items** (owner, 2026-12-10): could rc.2's jar fix it in a running jar without its program ending? A jar behaviour issue blocks rc.1 only if it touches version 1's bytes, the handover, the upgrade path or the MCP proxy, or if its known effect is a lost or doubled program; otherwise it goes to 3.0.0 final. An unexplained load failure blocks rc.1 only if the failing test is of the upgrade, the handover or the proxy; otherwise it goes to 3.0.0 final, its cause still owed. A load failure whose signature matches a cause fixed since, and whose test then runs clean in a stress run on current `main`, is closed with that run. A failure that stops trains blocks rc.1 whatever its test. A cause in the test itself is fixed, never excluded. A loaded window in which it doesn't fail closes nothing: the issue stays open, and a fresh agent reads the original failure's log to find the cause in the code or to name the merged PR that removed it.

Otherwise it goes to milestone 3.0.1 and doesn't block rc.1. 3.1 is for features and the removal of running without jars only. No known gap is accepted under clause 1 without the owner's explicit ruling.

**Version 1's text.** Any change to version 1's bytes, or to the text under "What freezes for good", needs the owner's ruling first. After rc.1 the protocol changes only for a defect an rc finds.

## Before rc.1

- [ ] **Every 3.0.x fix merged.** Each slice's stack is cleared by its refuter and merged one PR per red-and-fix pair. The milestone shows no open issue that isn't on the "Known gaps" list below.
- [ ] **No flaky test left that clause 4 holds for rc.1.** An unexplained failure in a test of the jar, the handover, the MCP proxy or the attach client, or one that stops trains, is fixed at its cause. A clock may bound a wait; it may not conclude a fact.
- [ ] **20 loaded runs in a row on macOS.** A run excused as macOS's exec security (the `EXEC-STALL-EVIDENCE:` line, with its proof kept) neither counts nor resets the streak.
- [ ] **20 loaded runs in a row on Linux.**
- [ ] **The remediation ledger** ([`review-3.0/REMEDIATION.md`](review-3.0/REMEDIATION.md)) names each 3.0.x fix's PR and its issue.
- [ ] **The delta review** of everything merged since the 3.0 remediation is run, and its findings are fixed or ruled on by the owner.
- [ ] **Jar protocol version 1 freezes at the tag.** `tests/wire_v1.rs`, `proto.rs` and `handover.rs` are reviewed one last time, and `docs/JAR_PROTOCOL.md` matches them.
- [ ] **The upgrade, read whole.** Every state from which a version-1 jar can't be upgraded or can't be asked again is listed, each with the test that covers it or the argument that it can't be reached. The rc.1 review reads `upgrade.rs` as one unit, by an agent that has seen none of the remediation.
- [ ] **Fixtures.** Every released jar and spyc, rcs included, starting with rc.1's, is a fixture on macOS and on Linux with the libc the release ships. CI holds each to the two rules in "Meeting another version" in [`docs/JAR_PROTOCOL.md`](../JAR_PROTOCOL.md): the current spyc drives a released jar (adopt it, talk to it, upgrade it to the current build), and a released spyc drives a current jar (welcomed at its version or refused with reason 3, the tab detached, nothing started twice). A third case follows the downgrade rule: a released binary as the upgrade target accepts a blob of a version it reads, and the upgrade completes with the program running on; it refuses a blob of a later version (reason 6), and the jar runs on.
  - **The jar-record fixtures.** rc.1's records replace `tests/fixtures/jar-record-held.txt` and `tests/fixtures/jar-record-panicked.txt` before rc.2, written by an rc.1 `spyc-jar` in the two tests `tests/fixtures/jar-record.md` names.
- [ ] **Version 1 against real use.** Every message kind, role, flag, refusal reason and describe key names the shipping 3.0 code that sends or reads it. Each that has none is cut from version 1 or kept, on the owner's ruling. The same inventory lists every process of clause 1, what it speaks to, and whether a test pins that.
- [x] **The `spyc-jar` crate's Rust API isn't a public interface.** Its README and crate docs say so: it's versioned in lockstep with spyc, with no stability promised to anyone else.
- [x] **The pages are read against the code.**
  - **The user pages are read against the code** at rc.1's base: `README.md`, `INSTALL.md`, `FEATURES.md` and `docs/features/`, `docs/KEYBINDINGS.md` and `src/ui/help.rs`, `CONFIGURATION.md` and `docs/config/`. A page says what a user sees and does.
  - **The design docs are read the same way:** `ARCHITECTURE.md`, `AGENTS.md`, `CONTRIBUTING.md` and `docs/JAR_PROTOCOL.md`. Text under "What freezes for good" changes only through the frozen-text PR, on the owner's ruling.
- [ ] **The size ratchets held.** At the commit proposed for rc.1, `git diff v2.4.0 -- src/size_guard.rs src/fn_size_guard.rs` shows no pin added or raised, or each one is justified in its PR (#1447).
- [ ] **`make package-check` passes** with no publish-age override.
- [ ] **The CHANGELOG reads right:** `make changelog` lists every merged PR under its type. #1504's subject is retyped in `.config/cliff.toml`.
- [ ] **Intel Macs dropped.** The release ships an Apple silicon macOS tarball only. `homebrew.yml` moves the tap's formula from `macos-universal` to `macos-aarch64` itself.

## rc.1

- [ ] `make release-prep VERSION=3.0.0-rc.1` on a release branch; its PR merges.
- [ ] `make release-tag VERSION=3.0.0-rc.1` on `main`.
- [ ] `release.yml` succeeds, its crates.io publish included. `homebrew.yml` and `apt.yml` skip an rc, so each is dry-run against it (`docs/RELEASE_ENGINEERING.md`, "Rehearsing the channels at rc.1"). Each artifact installs and runs on macOS (Apple silicon) and Linux (x86_64, aarch64).
- [ ] The soak: daily use with jars on, including `^d`, `:upgrade`, `spyc attach` and `spyc -r` across a logout and a reboot. A fix during the soak is a new rc.

## Between rc.1 and 3.0.0: keeping the tests honest

The 3.0 work added about 1,000 tests (1,978 at `v2.4.0`, 2,972 now), each seen failing before its fix. They guard the bugs found; these jobs keep them guarding as the code moves (owner, 2026-12-15). They run nightly, not on every pull request, and a finding becomes an issue sorted by the rule above.

- [ ] **Mutation run.** `cargo-mutants` nightly on the modules where a silent break costs most: the jar handover (`src/handover_fault/`, `src/app/project_move/`, `crates/spyc-jar/src/jar/`), session restore (`src/app/session_restore/`) and the pane restart (`src/app/pane_restart.rs`, `src/app/pane_starts.rs`). A mutant that survives is filed with its diff; a test that only its hang guard kills counts as a survivor.
- [ ] **Loaded run.** The whole suite three times beside busy loops, on Linux and on macOS, with `RUST_BACKTRACE=full`. A failure is filed with its log; it is never re-run to green.
- [ ] **A refuter's probe that breaks a change becomes a committed test** in that change's series. [`CONTRIBUTING.md`](../../CONTRIBUTING.md) → "A refuter checks each risky PR" says so.
- [ ] Each job has run clean for a week before the `v3.0.0` tag, or its findings are sorted.

## 3.0.0

- [ ] **The comment sweep**, run once the last 3.0.x fix has merged, so it doesn't conflict with branches in flight.
  - **A comment is written for a reader who wasn't there.** It says what the code does and why, in plain sentences. It may point to a GitHub issue or PR (`#NNNN`), a `SPYC-TRAP` slug or a doc section. It never uses a campaign's private label (S4, D2, R30a, P3-9, "slice X", "wave 2"), and never tells the review history ("the refuter on…", "the owner's word", "the 3.0 review's E7"). A label that stands for an issue becomes its `#NNNN`; a label that stands for nothing goes, and the comment states the reason itself. This covers test doc comments too.
  - **A guard holds it:** `comments_carry_no_reasoning_leakage`, or a guard beside it, refuses campaign labels and review-history phrases in comments. It fails closed, keeps a short list of real names that look like labels (`U8`, `X11`), and is seen red on the tree before the sweep starts.
  - **How it runs:** one agent, with the guard first, then the sweep one area at a time, one PR per area. A different agent reads a sample of each PR to check that no reason went with its label.
- [ ] **A shorter top level.** The repository's home page lists fewer files, in two steps.
  - **Step 1 is done:** `clippy.toml`, `deny.toml` and `cliff.toml` are in `.config/`, each tool pointed there, and the `Justfile` is gone.
  - **Step 2**, once the last 3.0.x fix has merged and with the documentation sweep: `ARCHITECTURE.md`, `BUILD.md`, `CONFIGURATION.md`, `DESIGN.md`, `FEATURES.md`, `INSTALL.md` and `ROADMAP.md` move into `docs/`, and `CONTRIBUTING.md`, `SECURITY.md` and `CODE_OF_CONDUCT.md` into `.github/`, where GitHub still finds them. Every link and guard is updated.
  - **What stays, and why:** `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` and `rust-analyzer.toml`, which their tools read only there; `AGENTS.md` and `CLAUDE.md`, which agents read at the root; and `README.md`, `LICENSE`, `CHANGELOG.md`, `Makefile` and `build.rs`.
- [ ] The soak ends with no open blocker.
- [ ] `make release-prep VERSION=3.0.0`, its PR, then `make release-tag VERSION=3.0.0`.
- [ ] The release notes say what 3.0 changes for a user: jars on by default, sessions that outlive spyc, no Intel Mac build, that running tabs without jars is deprecated and goes in 3.1 (#1612), and that a spyc built by `cargo install` can still crash where a git configuration names a user (#1456, INSTALL.md's words).

## After 3.0.0 (not blockers)

- [ ] Once a `gix-config-value` release includes GitoxideLabs/gitoxide#3259, bump gix and drop `vendor/gix-config-value` and its `[patch]`.

## Known gaps

Limits the owner accepted, each stated where it lives:

- The handover fault guard (#1423) can't follow a call through a stored value, or a write reached only through two ambiguous method calls in a row. Its module doc says so.
- A restart of a `[jar lost]` tab (#1582) looks for what the lost program left behind in its session and process group. A descendant that called `setsid` to leave both isn't found, so a restart can start beside it; the program itself is always found. The module doc that does the look says so.
- The same look counts only what started after the lost program, in the same boot (#1582). If a later group of that boot reuses the program's pid as its id, the look counts it too. The restart then refuses, though nothing of the program is left, and names no pid: it names what it counts only while the program itself runs as saved (#2048), so once the program has gone its own leftovers are refused beside unnamed too. The refusal is safe: it never starts beside a running copy.
- On macOS a clock step moves the boot time (`kern.boottime`) but no process's start (#1697), and macOS has no boot id here (#1708). A restart of a `[jar lost]` tab whose program has already gone can then read a step forward past the program's start as a boot after it, count nothing it left, and start beside a survivor. Reading `kern.bootsessionuuid` would close it, at the cost of an `unsafe` sysctl. ARCHITECTURE.md's `start-counts-from-a-kept-boot` note says so.
- A saved process without #1708's exact fields (a record 3.0 wrote, one carried forward without being judged, as a `[jar lost]` tab's, or one with ticks but no boot id) is judged by its start in seconds within 2 s: a process that took its pid within that slack reads as it, and on Linux a start an older build saved before a clock step mismatches until that boot ends. Records gain the fields as their processes are confirmed. The same note says so.
- When a jar doesn't answer an upgrade request within 88 s, the spyc that asked stops upgrading jars for the rest of its run (#1962) and flashes "jar upgrade stopped: …; the other jars run on their build". Nothing is lost: each jar and its program run on, on the build they had. The next spyc to run the session asks every jar again: `:upgrade` once a newer spyc is installed, or `spyc -r` after this spyc has ended.
- A tab without a jar (deprecated, #1612) doesn't get every signal at its default, as a jarred one does (#1696). spyc's own PTY start resets `SIGHUP`, `SIGINT`, `SIGQUIT`, `SIGTERM`, `SIGCHLD` and `SIGALRM` and empties the mask, so `nohup` isn't the jarless case. The gap is `SIGTTOU`, which spyc ignores itself, on every jarless run, as in 2.4.0, plus any other signal spyc inherited ignored outside those six. The SPYC-TRAP `jar-program-ttou-default` says so.
