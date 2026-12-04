# 3.0 release checklist (draft)

The steps from today's `main` to the `v3.0.0` tag. The owner's rule: no `v3.0.0-rc.1` tag until every 3.0.x issue is fixed. The release mechanics themselves are in [`docs/RELEASE_ENGINEERING.md`](../RELEASE_ENGINEERING.md) §5.

## Before rc.1

- [ ] **Every 3.0.x fix merged.** Each slice's stack is cleared by its refuter and merged one PR per red-and-fix pair. The milestone shows no open issue that isn't on the "Known gaps" list below.
- [ ] **No flaky test left.** A test that fails only under load is an rc.1 blocker, fixed at its cause. A clock may bound a wait; it may not conclude a fact.
- [ ] **20 loaded runs in a row on macOS.** A run excused as macOS's exec security (the `EXEC-STALL-EVIDENCE:` line, with its proof kept) neither counts nor resets the streak.
- [ ] **20 loaded runs in a row on Linux.**
- [ ] **The remediation ledger** ([`review-3.0/REMEDIATION.md`](review-3.0/REMEDIATION.md)) names each 3.0.x fix's PR and its issue.
- [ ] **The delta review** of everything merged since the 3.0 remediation is run, and its findings are fixed or ruled on by the owner.
- [ ] **Jar protocol version 1 freezes at the tag.** `tests/wire_v1.rs`, `proto.rs` and `handover.rs` are reviewed one last time, and `docs/JAR_PROTOCOL.md` matches them.
- [ ] **`make package-check` passes** with no publish-age override.
- [ ] **The CHANGELOG reads right:** `make changelog` lists every merged PR under its type. #1504's subject is retyped in `cliff.toml`.
- [ ] **Intel Macs dropped.** The release ships an Apple silicon macOS tarball only. Before the first release with that change, edit the Homebrew tap's `Formula/spyc.rb` once, so its URL names `macos-aarch64` in place of `macos-universal`. Otherwise `homebrew.yml` stops with "formula layout unexpected".

## rc.1

- [ ] `make release-prep VERSION=3.0.0-rc.1` on a release branch; its PR merges.
- [ ] `make release-tag VERSION=3.0.0-rc.1` on `main`.
- [ ] `release.yml`, `homebrew.yml`, `apt.yml` and the crates.io publish all succeed; each artifact installs and runs on macOS (Apple silicon) and Linux (x86_64, aarch64).
- [ ] The soak: daily use with jars on, including `^d`, `:upgrade`, `spyc attach` and `spyc -r` across a logout and a reboot. A fix during the soak is a new rc.

## 3.0.0

- [ ] The soak ends with no open blocker.
- [ ] `make release-prep VERSION=3.0.0`, its PR, then `make release-tag VERSION=3.0.0`.
- [ ] The release notes say what 3.0 changes for a user: jars on by default, sessions that outlive spyc, no Intel Mac build, and that running tabs without jars is deprecated and goes in 3.1 (#1612).

## After 3.0.0 (not blockers)

- [ ] Once a `gix-config-value` release includes GitoxideLabs/gitoxide#3259, drop the vendored `[patch.crates-io]` copy and the publish-age override that goes with it, and bump gix.

## Known gaps

Limits the owner accepted, each stated where it lives:

- The handover fault guard (#1423) can't follow a call through a stored value, or a write reached only through two ambiguous method calls in a row. Its module doc says so.
- A restart of a `[jar lost]` tab (#1582) looks for what the lost program left behind in its session and process group. A descendant that called `setsid` to leave both isn't found, so a restart can start beside it; the program itself is always found. The module doc that does the look says so.
- The same look counts only what started after the lost program, in the same boot (#1582). If a later group of that boot reuses the program's pid as its id, the look counts it too. The restart then refuses, though nothing of the program is left. The refusal is safe: it never starts beside a running copy.
- On macOS a clock step moves the boot time (`kern.boottime`) but no process's start (#1697), and macOS has no boot id here (#1708). A restart of a `[jar lost]` tab whose program has already gone can then read a step forward past the program's start as a boot after it, count nothing it left, and start beside a survivor. Reading `kern.bootsessionuuid` would close it, at the cost of an `unsafe` sysctl. ARCHITECTURE.md's `start-counts-from-a-kept-boot` note says so.
- A saved process without #1708's exact fields (a record 3.0 wrote, one carried forward without being judged, as a `[jar lost]` tab's, or one with ticks but no boot id) is judged by its start in seconds within 2 s: a process that took its pid within that slack reads as it, and on Linux a start an older build saved before a clock step mismatches until that boot ends. Records gain the fields as their processes are confirmed. The same note says so.
