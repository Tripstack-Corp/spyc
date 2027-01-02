# spyc — Release Engineering & Public Launch

> Planning + living-process doc. The **process** half (streams, versioning,
> cadence, security) is public and carries to the repo; the **one-time
> deployment checklist** (§12) is setup scaffolding for the public 2.0 launch.
> Modeled on FreeBSD's release-engineering process, right-sized for a small team
> and phased in.

## 1. Philosophy

FreeBSD's release model is the gold standard for *predictable* software: a
rolling development head, conservative stabilization branches, frozen release
branches that only take vetted fixes, signed artifacts, and published support
windows. spyc adopts the **shape** of that model — the value is the
predictability, not the bureaucracy — and phases it in:

- **Stage 1 (launch):** `main` (CURRENT) + tagged RELEASEs cut through a short
  BETA/RC freeze, a single supported line, GitHub Security Advisories for
  vulns. Enough structure to be trustworthy; not so much it stalls a small team.
- **Stage 2 (maturity):** introduce `stable/N` + `releng/N.M` branches and
  backports once two major lines need parallel support. Don't pay for it before.

Principles: every released artifact is **reproducible** (pinned toolchain,
`--locked`) and **signed**; every release has **notes** (git-cliff +
human-written highlights); support windows are **published**; security has a
**single front door**.

## 2. Release streams (the FreeBSD model, mapped)

> **What actually happens today: every release is tagged on `main`.** No
> `stable/*` or `releng/*` branch has ever existed — v2.0.0 through v2.1.1 were
> all cut from `main`, and `make release-tag` *refuses to run anywhere else*
> (`test "$(git rev-parse --abbrev-ref HEAD)" = "main"`). The multi-stream model
> below is the intended shape, not the current one; §2a says when it becomes
> necessary and what has to change to adopt it. It is recorded here rather than
> deleted because the reasoning still holds — but a document that describes a
> process the repo does not run is worse than no document, so read the table
> with the Status column.

| FreeBSD | spyc | Git ref | Audience | Stability | Status |
|---|---|---|---|---|---|
| `-CURRENT` | **CURRENT** | `main` | contributors, early adopters | rolling, may break | **live** |
| `-RELEASE` | **RELEASE** | tag `vN.M.P` | end users | frozen snapshot | **live** (tagged on `main`) |
| `-STABLE` | **STABLE** | `stable/N` (per major) | users wanting fixes without churn | behavior-stable within major N | *not implemented* |
| `releng/*` | **release branch** | `releng/N.M` | release engineering | frozen; security/errata only | *not implemented* |
| snapshots | **SNAPSHOT** | CI artifacts off `main` | testers | nightly/weekly, unsigned-prerelease | *not implemented* |

- **CURRENT (`main`)** — all development lands here, gated by CI.
- **RELEASE** — a `vN.M.P` tag on `main`, produced by `make release-prep` on a
  branch, merging that PR, then `make release-tag` on `main`. A patch release
  works the same way: land the fix on `main`, then tag. v2.1.1 was cut exactly
  so, one commit after v2.1.0.
- **STABLE / release branches** — the planned shape, below.

### 2a. When the branch model becomes necessary

Tagging patches off `main` works while `main` contains nothing that shouldn't
ship in a patch. That held for v2.1.1: `main` was v2.1.0 plus one packaging fix.
It stops holding the moment you need to patch `N.M` *after* `N.M+1` work has
landed — the fix and a pile of unrelated features would then be on the same
commit, and there is no way to tag one without the other.

That is the trigger. Adopting the model at that point means:

- fork `releng/N.M` from the release tag, cherry-pick the fix, tag `vN.M.P+1`
  there;
- relax `release-tag`'s `main`-only check to accept `releng/*` (the check exists
  so a tag can't be cut off a feature branch by accident, which is still worth
  keeping — it needs widening, not removing);
- `stable/N` only earns its keep with more than one live minor, so it can wait
  until then.

**MFC / backport rule** (applies once release branches exist): a fix flows
*toward* stability — land on `main`, then a labelled cherry-pick PR backports it
to `stable/N`, then to `releng/N.M`. Never the reverse.

## 3. Versioning

SemVer, with FreeBSD's patch-level mapping made explicit:

- `MAJOR.MINOR.PATCH` — `MAJOR.MINOR` is the release line (and would name its
  branch, `releng/2.0`, once §2a's branches exist), `PATCH` is FreeBSD's `-pK`
  errata/security level (`v2.0.0` → `v2.0.1` → …).
- **What `main` carries between releases: `N.M.0-CURRENT`** — the *next* minor,
  suffixed to mark it as the rolling CURRENT stream (`2.1.0-CURRENT` while 2.1
  is in development). It is **static** for the whole cycle: no PR bumps it, and
  the release PR is what strips the suffix to `N.M.0`. Three consequences:
  - A dev build is self-identifying: `spyc --version` prints
    `2.1.0-CURRENT (<sha>)`. The SHA gives exact build identity, which is what
    the former bump-every-PR rule provided.
  - Version-line merge conflicts stop happening, since nothing edits that line.
    The `spyc-semver` driver goes dormant on CURRENT (it parses plain triples
    and declines a `-CURRENT` line) and still serves release branches.
  - Nothing publishes a CURRENT version: only `v*` tags trigger `release.yml`,
    and CURRENT is never tagged. Were one ever packaged, `make deb`'s
    `DEB_VERSION` tilde-forms it to `2.1.0~CURRENT`, which dpkg sorts *below*
    the real `2.1.0` — the same ordering rule the `2.0.0~rc.N` debs rely on.
  - After a minor ships, a follow-up PR opens the next cycle by setting `main`
    to the following `-CURRENT`: `make set-version VERSION=N.M.0-CURRENT`,
    then `cargo update -p spyc -p spyc-jar`. When a patch follows within days,
    `main` stays at `N.M.0` until its tag, and then goes to the next `-CURRENT`.
  - **During a release candidate's soak, `main` carries that rc's version**
    (`2.2.0-rc.1`). The rc's release PR sets it, a fix merged during the soak
    builds as `2.2.0-rc.1 (<sha>)`, and the next rc or the release itself is
    another release PR. Returning to `-CURRENT` between rcs would cost a second
    PR per rc and buy nothing the SHA doesn't already give.
- **Prereleases:** `vN.M.0-beta.1`, `vN.M.0-rc.1` — published as GitHub
  *pre-releases* (the "Latest" badge stays on the last stable), and cut with the
  same two `make` steps as a release (§5). A prerelease gets no `CHANGELOG.md`
  section: `.config/cliff.toml`'s `tag_pattern` matches stable tags only, so the final
  release's section covers the whole cycle instead of only the commits after
  its last rc. Its GitHub release notes are every commit since the last stable
  release.
- **Breaking changes** bump MAJOR and (Stage 2) start a new `stable/N`.
- **Reproducibility:** the pinned `rust-toolchain.toml` + `--locked` mean a tag
  rebuilds bit-stable across runners.

> **Launch number: `2.0.0`.** spyc keeps its name and its version line — the
> public launch is a deliberate major bump from the current `1.9x` development
> line, not a reset to `1.0.0`. (The `1.0.0`-reset option only existed under the
> abandoned clean-slate rebrand; staying spyc, we continue the line.)

## 4. Branch & tag topology

> **The planned topology (§2a), not the current one.** Today the graph is a
> straight line: every tag from `v2.0.0` to `v2.1.1` sits on `main`, with no
> `stable/*` or `releng/*` branch in existence.

```mermaid
gitGraph
   commit id: "dev"
   commit id: "dev2"
   branch stable/2
   checkout stable/2
   commit id: "stabilize"
   branch releng/2.0
   checkout releng/2.0
   commit id: "freeze" tag: "v2.0.0-rc.1"
   commit id: "ship" tag: "v2.0.0"
   commit id: "errata" tag: "v2.0.1"
   checkout main
   commit id: "dev3"
   checkout stable/2
   commit id: "backport"
   branch releng/2.1
   checkout releng/2.1
   commit id: "freeze2" tag: "v2.1.0"
```

(`spyc`'s own pager renders this; so does GitHub.) Stage 1 collapses the middle:
tag RELEASEs directly off `main` until a second major needs `stable/`.

## 5. The release cycle

**Stage 1 (single line, what we launch with):**

1. Development accrues on `main`, which sits at `N.M.0-CURRENT` (§3); CI green
   on every PR.
2. **Cut RC:** the two steps in 4, with `VERSION=N.M.0-rc.1`. The tag has to
   sit on a commit whose `Cargo.toml` says `N.M.0-rc.1`: the crates job
   publishes whatever version the manifest carries, and the binaries report it.
   The release PR sets it, and `make release-tag` checks it. `release.yml` then
   builds + publishes a GitHub *pre-release* with full artifacts, and
   crates.io takes it as a prerelease. The Homebrew tap and apt carry stable
   releases only, so an rc updates neither; at rc.1, dry-run both (§8,
   "Rehearsing the channels at rc.1"). Soak (e.g., 3–7 days / dogfood).
   An rc soaks the code its release ships, so no code may read the version
   (its `-CURRENT` or `-rc.N`) to decide what a build does: the release would
   run what no rc ran. `src/version_guard.rs` names every read
   of the version, each printing or naming it whole, and fails on any other.
3. Fix blockers on `main`, which stays at `N.M.0-rc.1` (§3); cut `-rc.2` the
   same way as needed.
4. **Release — two steps, because `main` only takes PRs.** A single
   bump-commit-and-tag would put the tag on a release-branch commit that the
   squash-merge then orphans, leaving it outside `main`'s history:
   1. On a `chore/release-N.M.P` branch: `make release-prep VERSION=N.M.P` —
      strips the `-CURRENT` suffix to the real version, prepends the git-cliff
      section, commits. Open it as a PR and merge it.
   2. On `main` once merged: `make release-tag VERSION=N.M.P` — verifies the
      merged commit really is that version, that the changelog has its section,
      and that `HEAD` is `origin/main`, then tags. Push the tag →
      `release.yml` publishes the RELEASE.
   Then open a follow-up PR setting `main` to the next `-CURRENT`.
   The release's `spyc` and `spyc-jar` are from then on test fixtures, an
   rc's as much as a release's, kept where the release keeps them: in its
   tarballs on the GitHub release, which nothing prunes or changes (RC
   retention, below, deletes only rcs from before 3.0). CI runs
   `make test-jar-compat` on Linux (`ci.yml`'s `test-scripts` job, the static
   musl build) and on macOS (`jar-compat.yml`): `scripts/jar_fixtures.py` lists
   every release and rc from 3.0.0-rc.1 on, fetches each one's binaries for
   the runner's platform into `<build dir>/jar-fixtures/<tag>/`, and runs
   `tests/jar_compat.rs` with `SPYC_OLD_BIN` and `SPYC_JAR_OLD_BIN` naming
   them, failing on a release it can't fetch or a release tag with no
   release that `release.yml` isn't still publishing. 3.0.0-rc.1's are the
   first. `jar-compat.yml` runs once `release.yml` has published; after
   tagging, check that its run and the next `ci.yml` run name the new tag.
5. **Patch:** same two steps with `VERSION=N.M.(P+1)`. (Stage 2: cherry-pick
   onto `releng/N.M` first.)

**Jars at a release.** Each tab's program runs in a `spyc-jar` that outlives
the spyc that started it, so a jar a release ships keeps running under later
installs. Four things follow, each written into the steps above or §5a:

- An rc runs what its release will: no code reads the version's prerelease
  part (step 2).
- `spyc-jar` carries spyc's version and publishes with every tag, its first
  publish by hand at `v3.0.0-rc.1` (§5a).
- Every release's and rc's `spyc` and `spyc-jar` from 3.0.0-rc.1 on are
  fixtures CI drives beside each later build (step 4).
- CI runs the jar tests on Linux and on macOS (`macos-test.yml`, and
  `jar-compat.yml` for the released jars), but a release waits only for Linux's
  (§8, `release.yml`). So before a tag, `make check-ci` passes on a quiet Apple
  silicon Mac at the commit to be tagged: that is the release's macOS run.

**Stage 2 (parallel majors):** add a freeze on a `releng/N.M` branch forked
from `stable/N`, run `-beta.X` → `-rc.X` → `vN.M.0` on that branch, and keep
`main` open for the next major. The Release Manager owns the freeze window.

Each tag matching `v*` triggers `release.yml` (§8); `-beta`/`-rc` tags are
auto-marked pre-release by pattern.

**RC retention:** `release.yml` keeps every rc from **3.0.0-rc.1** on: each one's
`spyc` and `spyc-jar` are test fixtures (step 4), and a fixture whose release is gone
fails CI. Of the rcs before 3.0 it keeps the **3 most recent**, deleting older ones
(release + git tag + assets) on every publish. Only `-rc` pre-releases are pruned —
stable `vN.M.P` releases are never touched. The rcs before 3.0 are throwaway soak
builds (~38 MB of assets each); the changelog and stable tags are the durable record.

**No rc in apt.** The apt archive carries stable releases only, as the Homebrew
tap does: an rc reaches its testers as a GitHub pre-release. `apt.yml` runs
`scripts/prune-apt-repo.sh` on every publish, before regenerating the index:

- **Every prerelease deb is dropped**, whether or not its final release has
  shipped, so a stable release published during another version's soak (a
  2.4.1 during 3.0.0's rcs) adds no rc to the archive.
- **Stable versions are never pruned** — pinning an older release is legitimate.

The prune runs in the same step as the reindex on purpose: `Packages` /
`Release` / `InRelease` are GPG-signed over the file set, so deleting debs
without regenerating and re-signing would leave the signed index advertising
files that are gone, failing apt's hash check on every client. That is also why
the archive can't be edited by hand — there is nowhere to edit it (it exists
only as a Pages artifact, rebuilt per publish), and the signing key only exists
inside the `apt-publish` environment. To purge retroactively, dispatch `apt.yml`
with any recent tag; the prune runs on the way through.

The policy also decides what gets BUILT. `apt.yml` materializes one empty
placeholder per candidate version, runs this same script over them, and builds
only the survivors — the script is purely filename-driven, so it yields the same
answer against placeholders as against real debs, and the retention rule stays
in one file rather than being restated in the workflow.

Inspect the policy against a directory of debs without publishing:
`make apt-prune-check APT_REPO=<dir>`.

### 5a. Three crates publish, in order

`spyc-vt-sys` and `spyc-jar` must reach crates.io **before** spyc. Packaging
drops a dependency's `path`, so spyc's published manifest resolves each from
the registry by its `version`. That gives two requirements, and the first
release carrying `spyc-vt-sys` needed both fixed (#490):

- **The dependency carries a version.** `spyc-vt-sys = { version = "0.3.0",
  path = "crates/spyc-vt-sys" }`. Without it `cargo package` refuses outright
  (*"all dependencies must have a version requirement specified when
  packaging"*). Bump the requirement whenever the crate's own version moves;
  cargo rejects a path crate whose version no longer satisfies it, so a missed
  bump fails the build rather than shipping.
- **The two crates go before spyc, and all three after the GitHub release.** A
  version on crates.io can't be taken back, so a build that fails, or a Mac
  runner that never comes, leaves nothing there. The `crates` job in
  `release.yml` publishes `spyc-vt-sys`, then `spyc-jar`, then spyc. Each step
  checks crates.io for that version first and skips it if it's there, so a
  re-run is a no-op and a release that didn't move `spyc-vt-sys` republishes
  nothing for it. Use "Re-run failed jobs": "Re-run all jobs" on a tag that
  isn't the newest stable one sets Homebrew back to that version.

By hand, the same order. crates.io takes no token while a crate requires
trusted publishing, so first turn that off on each crate's settings page, and
on again after:

```
age=CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow
env $age cargo publish --locked -p spyc-vt-sys
env $age cargo publish --locked -p spyc-jar
env $age cargo publish --locked -p spyc
```

`spyc-jar` is the jar that holds a pane's program (`crates/spyc-jar`). spyc's
package installs its binary through a `[[bin]]` that calls the crate, so
`cargo install spyc` carries both binaries.

**A new crate's first publish is manual.** Trusted Publishing mints a token
only for a crate that already exists and names this repo and `release.yml` as
its trusted publisher. So, once per new crate:

1. `cargo publish -p <crate>` with a personal crates.io token
   (`cargo login`, or `CARGO_REGISTRY_TOKEN` for the one command).
2. On the crate's crates.io settings page, add a trusted publisher: repository
   `Tripstack-Corp/spyc`, workflow `release.yml`.

From then on the release job publishes it like spyc.

**`spyc-jar` takes spyc's version, in lockstep.** spyc's `spyc-jar` binary is
built from the `spyc-jar` crate, so `cargo install spyc` builds the jar
crates.io holds at the version spyc asks for. Versioned apart, a jar
version is published once and skipped by every release after it, so
`cargo install` would build later releases' jars from an earlier one's code.
So
`make set-version` (which `release-prep` runs) moves spyc's version,
`spyc-jar`'s and spyc's requirement on it, which is exact
(`spyc-jar = { version = "=N.M.P", … }`), together. Every tag then publishes
both, an rc's as prereleases. `make release-tag` and the `crates` job refuse
a tag the jar's version doesn't match, and
`scripts/test_jar_version_lockstep.py` fails CI while the versions differ.

**`spyc-jar` had its first publish by hand** (2026-12-22): a placeholder,
`3.0.0-rc.0`, with this repo's `release.yml` as its trusted publisher. So the
`crates` job publishes it with every tag that carries the jar, from
`v3.0.0-rc.1` on.

**CI checks this on every PR.** `make package-check` (the `package` job) runs
`cargo package --workspace`. That packages the three crates and builds each
from its own tarball, spyc against the others' through cargo's temporary local
registry. A file the build needs but the package leaves out (#426) fails there,
and so does a dependency the registry can't resolve. It can't show one thing:
that registry has no publish times, and `.cargo/config.toml` refuses a version
less than a week old, which spyc's own jar is when spyc is published. So the
`crates` job publishes with `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow`,
and `scripts/test_jar_version_lockstep.py` runs that step to check it.

A `[patch]` doesn't reach a published package. `vendor/gix-config-value` holds
upstream's fix for a crash when several threads look a user up for a `~name/`
path in a git configuration (#1456): the release binaries, and so Homebrew and
apt, have it; `cargo install spyc` builds crates.io's gix-config-value and
doesn't, until gix releases the fix. INSTALL.md tells those users, and the
release notes say it too.

The gix bump that brings the fix, dependabot's as a rule, shows the copy is
due to go: once `gix-config-value` moves to another version, cargo leaves the
`[patch]` unused, and `the_build_looks_users_up_with_getpwnam_r` fails on that
PR and says what to do. Drop the copy, its `[patch]` and `exclude` entries in
`Cargo.toml`, the two tests that read it, and what INSTALL.md, SECURITY.md,
`.config/deny.toml` and this page say about it.

The three package separately, which is what makes the vendored archives
affordable: `spyc-vt-sys` measures **3.6 MiB** as a `.crate` (four
archives — spyc no longer vendors `x86_64-apple-darwin` — 10.7 MiB
unpacked), spyc's own 2.8 MiB and `spyc-jar`'s 73 KiB, so each is
independently well inside crates.io's 10 MiB cap instead of sharing one
budget. The figures are from an actual `cargo package` (`make package-check`,
2026-11-30), not arithmetic — re-measure on a pin bump, since the archives are
most of the first number.

`spyc-vt-sys` is versioned independently of spyc and only moves when the pin or
the bindings move. A spyc release that changes neither republishes nothing.
A change to any file the crate publishes moves its version before the next
tag, or crates.io keeps the old copy and `cargo install spyc` builds against
it while every build here uses the new one (0.2.0 stayed 0.2.0 through the
libghostty-vt 1.0.1 pin and its archives; 0.3.0 carries them).
`scripts/test_vt_sys_version.py` fails CI while a published file differs from
the newest release tag and the version doesn't.

## 6. Maintenance: Errata & Security (EN / SA)

FreeBSD splits post-release fixes into **Errata Notices** (critical non-security)
and **Security Advisories**. spyc's equivalents:

- **Security front door:** `SECURITY.md` (already in repo — add a *Supported
  Versions* table) pointing at **GitHub private vulnerability reporting**
  (Security tab → advisories). Triage → fix on `main` → backport to every
  supported `releng/*` → coordinated patch release `vN.M.(P+1)` → publish a
  **GHSA** with a CVE if warranted. Credit reporters.
- **Errata:** critical non-security regressions get the same backport-and-patch
  path, announced in the release notes under a dedicated "Errata" heading.
- **Signing:** release notes + `SHA256SUMS` are signed (§9) so an advisory's
  artifacts are verifiable.
- **Supply chain:** `audit.yml` owns it — the full `make deny` (advisories, bans,
  licenses, sources) weekly *and* on `workflow_dispatch`, against a freshly
  fetched RUSTSEC DB, so advisories surface between releases even with no commits.
  Deliberately **not** in `ci.yml`'s PR gate (the fetch made commits
  network-dependent and segfaulted a runner mid-check). **Dispatch it before
  cutting a release**, and after merging anything that moves `Cargo.lock`;
  optionally Dependabot for the Actions themselves. It reports no advisory on
  `vendor/gix-config-value`: before a release, look that crate up by hand
  (SECURITY.md, "Supply-chain controls").

## 7. Support & EOL policy

Publish this table in the README/SECURITY.md and keep it current:

| Stream | Supported? | Window |
|---|---|---|
| Latest RELEASE (`vN.M.x`) | ✅ full (features land in next minor; fixes as patches) | until 2 minors newer ships |
| Previous minor (`vN.(M-1).x`) | ✅ security + errata only | 3 months after the newer minor |
| `stable/N` (current major) | ✅ (Stage 2) | life of major N |
| Older majors | ❌ EOL | — |
| `nightly` / RC | ⚠️ testing only | never "supported" |

Right-sized for launch: **support the latest RELEASE; security-patch the
previous minor for a short tail.** Expand windows as the user base grows.

## 8. CI/CD pipelines (GitHub Actions)

The workflows under `.github/workflows/`. All pin the toolchain via
`rust-toolchain.toml` and run cargo with `--locked`. The local `make` targets
are the source of truth — Actions *call them* so local and CI never drift.

> **Dev-platform: RESOLVED (2026-07-02) — full move to GitHub.** All dev + CI run
> on GitHub Actions; `bitbucket-pipelines.yml` is retired (archived under
> `docs/archive/`). **`ci.yml`, `audit.yml`, and `release.yml` are implemented**
> (the last with keyless signing, no secrets). The **Homebrew tap is live** —
> `Tripstack-Corp/homebrew-tap` carries a `Formula/spyc.rb` that installs the
> signed release tarballs (macOS arm64 + Linux x86_64/aarch64) and supports
> `--HEAD` source builds. **`apt.yml` is implemented** — it builds `.deb`
> packages and publishes a signed apt repository to GitHub Pages (see below).
> `snapshot.yml` (nightly cadence) remains to build.

### `ci.yml` — quality gate (PR + push to `main` + release tag) — **IMPLEMENTED**
- Direct port of the retired `bitbucket-pipelines.yml`: `lint` (fmt + clippy) ∥
  `test` on PRs, plus a `coverage` job (`cargo llvm-cov --locked
  --all-targets --failure-mode all --fail-under-lines 84`) on pushes to
  `main`. Supply-chain (cargo-deny) moved to `audit.yml` — see §6. Toolchain cached via
  `Swatinem/rust-cache`; `cargo-llvm-cov` is the same sha-pinned prebuilt binary
  as before; `CARGO_INCREMENTAL=0` throughout. The `coverage` job passes
  `workspaces: ". -> target-cov"` to rust-cache — it resolves the target dir at
  its own step, so without that it caches an empty `target/` and recompiles the
  dependency tree cold every run. Make it a required status check in
  branch protection. The required contexts are exactly `Lint (fmt, clippy)` and
  `Tests (cargo test --all-targets)` — a job's **`name` IS its context**, so
  renaming either one is a three-step operation: drop the old context from
  protection, merge the rename, add the new context. Renaming without that dance
  deadlocks every open PR on a context that will never report again.
- **`macos.yml`'s `lint-macos`** (`Lint macOS (fmt, clippy)`, #76) runs the same
  `make fmt-check lint` on `macos-latest`, so code behind
  `cfg(target_os = "macos")`, which the Linux clippy compiles out, is linted.
  macOS runners are often short, so it runs with the macOS link jobs: on a PR
  that changes how spyc builds or links, on every version tag, and by hand
  (`gh workflow run macos.yml --ref <branch>`); every change is also linted on
  the developer's Apple silicon Mac by `make check-ci`. It runs no tests and no
  workflow lint, and is not a required context. Together the two lint jobs cover
  OS-gated code both ways; `make lint-linux` stays as the local check before a
  push.
- **The Linux tests run in parts, side by side:** `test-part` runs
  `make test-shard` with `SHARD` one of `docs`, `guards`, `remote`, `lib-slow`,
  `lib-harness`, `lib-app`, `lib-rest`, `programs-sessions` and `programs-rest`,
  and `test-scripts` the scripts' tests, the released jars, and
  `make test-shards-check`, which fails unless the parts hold each test of
  `make test` once. The required
  `Tests (cargo test --all-targets)` is a last job that passes only when every
  part did.
- **A PR that changes only documentation runs less:** the `changes` job reads
  what the PR changes (`scripts/docs_only.py`), and for docs alone `test-part`
  runs the `docs` part, every test that reads a doc, and `test-scripts` only
  the scripts' tests. `lint` and `package` run as on any PR, and
  `shipped-targets.yml` links nothing. A push, a tag, a run by hand and a change
  the job can't read get the full run, and the required check fails if the job
  didn't say which run it was.
- The `test-scripts` job runs `make test-jar-compat`: each released `spyc-jar`
  from 3.0.0 on, fetched from its release, driven by this build's client
  (§5, step 4).
- **Follow-up:** extend the trigger to `stable/*` / `releng/*` once Stage 2
  branches exist.

### `release.yml` — build, sign, publish (on tag `v*`) — **IMPLEMENTED**
- **Trigger:** `push: tags: ['v*']`. Detect `-alpha`/`-beta`/`-rc` → mark GitHub
  Release as *pre-release*.
- **Build matrix** (calls the existing Makefile targets):
  - `macos-latest` → `make release-macos` (arm64 only; spyc no longer builds
    for Intel Macs).
  - `ubuntu-latest` → `make release-linux-x86` + `release-linux-arm` (musl
    static via `cargo-zigbuild`, already wired).
- **Tests first:** the `tests` job calls `ci.yml` at the tag's commit.
  `publish` needs it, and `crates` needs `publish` (§5a), so a tag whose Linux
  tests fail publishes nothing (`scripts/test_release_waits_for_tests.py`).
  Neither waits for the macOS tests: a GitHub macOS runner may not come for
  hours, and the macOS run is the one on a Mac before the tag (§5).
  `macos-test.yml` still runs at the tag, so look at its result.
- **When the tests fail at a tag:** if a runner or the network failed, re-run
  the failed jobs; what they held then runs. If the code is at fault, delete the
  tag (`git push origin :refs/tags/vN.M.P`, then `git tag -d vN.M.P`), fix it on
  `main`, and tag the fixed commit with the same version, of which nothing was
  published. (A crate first published by hand, §5a, is out already: if the fix
  changes it, take the next version.) Don't leave the tag: `make
  test-jar-compat` fails on a release tag with no release.
- **Package:** each build job hands on its programs, not an archive, and the
  `archives` job packs all three from them with `scripts/release_archives.py`;
  nothing is built twice.
  - `stage` copies a target's `spyc` and `spyc-jar`, writes what that `spyc-jar
    build-info` printed beside them and a `SHA256SUMS` of the three. It runs where the
    programs run: `macos` for the Mac's, `linux` for x86_64's, and `linux-arm`, on
    an arm64 runner, for those `linux` cross-built for aarch64. A build-info that
    names another commit than the tag's fails it.
  - The `licences` job goes first: it runs `make licences`, for the notices of
    everything built into any target's programs (`scripts/licence_notices.py`;
    BUILD.md, "Licence notices"). The `macos` and `linux` builds embed them. Each
    target's `spyc --licenses` must print that very file, aarch64's in `linux-arm`, or
    its job fails. `pack` puts that one file, `THIRD-PARTY-LICENSES`, into every archive
    beside `LICENSE`, and fails when it is missing, cut short, made from another
    `Cargo.lock` or leaves a target out.
  - `pack` checks each file against its `SHA256SUMS`, packs the archives and
    reads them back; `publish` reads them again (`check`) before it writes
    `SHA256SUMS` and signs. A missing target or file, another commit's
    build-info, or a program that isn't the same bytes in every archive
    fails the release before anything is published.
- **Sign (§9):** GitHub artifact attestations (SLSA provenance, keyless OIDC) +
  sign `SHA256SUMS` (cosign keyless, and/or `make dist-sign` GPG with `GPG_KEY`
  secret).
- **Notes:** `make changelog` (git-cliff) for the generated section + a hand-
  written highlights block (the 1Password/Slack "changelog for humans" style the
  backlog calls for). As built: a stable tag's notes are `git cliff --latest`,
  its whole cycle. A prerelease tag isn't a git-cliff boundary (§3), so its
  notes are `git cliff --unreleased --tag <tag>`, every commit since the last
  stable release.
- **Publish:** create the GitHub Release, attach the three
  `spyc-vN.M.P-<target>.tar.gz` (each holding `spyc` and `spyc-jar`,
  `LICENSE`, `README.md` and `THIRD-PARTY-LICENSES`, and the other two targets'
  programs under `lib/spyc/targets`),
  `SHA256SUMS`, signatures. Then **dispatch** `homebrew.yml` + `apt.yml`: a
  GITHUB_TOKEN-created release does NOT fire their `on: release` triggers (GitHub
  blocks token events from cascading), so release.yml runs them via
  `gh workflow run` — the one event a GITHUB_TOKEN can trigger.
- **Permissions:** `publish` has `contents: write`, `id-token: write`
  (attestations) and `attestations: write`; `after-release` has
  `contents: write` (old rcs) and `actions: write` (dispatch the channel
  bumps); `crates` has `id-token: write`.
- **As built (deviations from the sketch above):** the `macos`/`linux` build
  jobs run per-runner and call the platform Makefile targets directly (rather
  than `make dist` / `make dist-checksums`, which build *all* platforms on one
  host); a `publish` job downloads the archives, computes `SHA256SUMS`,
  and creates the release with `gh release create` (no third-party publish
  action). Three platform tarballs ship, each
  holding `spyc` and `spyc-jar`, which the `.deb`s and the Homebrew formula
  install side by side (`scripts/test_release_archives.py`,
  `scripts/test_release_ships_spyc_jar.py`). Signing
  is **keyless only** — build-provenance attestations + a cosign-signed
  `SHA256SUMS.cosign.bundle`; GPG (`make dist-sign`), the Homebrew tap, and the
  hand-written highlights block are fast-follows. Zig for the musl cross-links
  comes from `mlugg/setup-zig`; `cargo-zigbuild` + `git-cliff` from
  `taiki-e/install-action`.

### `snapshot.yml` — nightly CURRENT builds (schedule + manual)
- `schedule` (nightly) + `workflow_dispatch`. Build `main` with the release
  matrix, publish/refresh a single rolling `nightly` pre-release (delete-and-
  recreate, or a dated tag pruned to last N). Unsigned-acceptable; clearly
  labelled "testing only."

### `audit.yml` — supply-chain drift (schedule) — **IMPLEMENTED**
- Weekly `cargo deny check advisories` (fresh RUSTSEC DB) + `cargo outdated` +
  `cargo tree --duplicates` (Mon 06:00 UTC + manual dispatch). Ported from the
  retired Bitbucket `weekly-deps` pipeline. The old Bitbucket→Slack failure
  notification does *not* carry over — add a GitHub-issue/Slack step if wanted.

### `codeql.yml` — static analysis (push to `main` + schedule) — **IMPLEMENTED**
- `actions` + `rust` legs, both `build-mode: none` — CodeQL's Rust extractor
  reads source and never invokes cargo, so no build cache shortens it.
- **Deliberately off the PR path.** CodeQL is not a required context, so a
  per-PR run gated nothing while costing ~12 min a push (the `rust` leg measured
  601-737s; the `ci.yml` gate is ~70s). Every push to `main` queues an analysis;
  the Monday 05:00 UTC sweep re-runs newly published queries against unchanged
  code.
- **The concurrency group must not cancel in progress.** The `rust` leg outlasts
  the gap between merges, so `cancel-in-progress: true` meant no analysis ever
  finished — four consecutive main pushes were cancelled mid-leg (the last at
  461s) and `main` went unscanned. Queueing is bounded: a group holds at most one
  pending run, so a burst drops the superseded middles and converges on HEAD.
- Migrated off GitHub's **default setup**, whose triggers are fixed and cannot
  be narrowed. Default setup must stay **disabled** in repo settings — an
  advanced-setup upload is rejected while it is on. Re-enabling it in the UI
  silently restores the per-PR cost this workflow exists to avoid.
- `python` is not analyzed: spyc's Python is the dev and test helpers under
  `scripts/` and `spikes/`, which ship in no artifact.

### `homebrew.yml` — tap bump (on release published) — **TAP LIVE**
- `Tripstack-Corp/homebrew-tap` is live with `Formula/spyc.rb` (pins the release
  version, its per-platform tarball URLs + SHA256s, and a `--HEAD` source build).
  On a stable publish this workflow recomputes the SHAs and pushes the formula
  bump. An Intel Mac's block names the last 2.x release, and a bump leaves it
  alone (the workflow's header says how it got there, and what a later 2.x
  needs). The tap carries stable releases only: a published prerelease skips
  it, and a dispatch for an rc tag fails unless it is a dry run. Auth is an
  org-owned GitHub App (contents:write on the tap repo, no personal PAT): the
  `homebrew-tap` environment's `HOMEBREW_APP_CLIENT_ID` variable (the App's
  client ID, which is public) and `HOMEBREW_APP_KEY` secret mint a short-lived
  token via `actions/create-github-app-token`. The job fails when either is
  missing, rather than skipping: a skip is green, and the formula would stay
  behind without anyone seeing it.

### `apt.yml` — signed apt repo publish (on release published) — **LIVE**
- On a stable publish (an rc publishes nothing, as with the tap): download the
  release's Linux tarballs, build
  `.deb`s (`make deb`, which fails on a tarball of a release from 3.0.0 on
  that has no `spyc-jar`, so the publish fails rather than ship a spyc that
  starts no tab, or on one from 3.1.0 on that has no
  `THIRD-PARTY-LICENSES`; `make deb-targets`, which fails on one from 3.1.0 on that
  carries no other target), regenerate the apt index (`apt-ftparchive`), sign the
  `Release` file with the signing key, and deploy the archive to GitHub Pages as
  a **workflow artifact** — served at `https://tripstack-corp.github.io/spyc`,
  so users `apt install spyc` / `apt upgrade`. The job fails when the signing
  key is absent, rather than skipping: a skip is green, and the archive would
  stay behind without anyone seeing it.
- **No `gh-pages` branch, by design.** It used to hold the archive, and because
  `git clone` fetches every branch that made a clone of the SOURCE repo 255 MiB
  against 14 MiB of project — every `.deb` ever published, including 22 already
  pruned from the index and unfetchable by any client. A user reported the
  checkout time. Pages now deploys from an artifact (`build_type: workflow`),
  which needs no branch and keeps the URL, so no `sources.list` had to change.
- **The archive is a pure function of the releases.** Nothing stores debs:
  every version in the index is rebuilt from its own release tarball on each
  publish. Attaching them as release assets was the obvious alternative and is
  impossible retroactively — this repo has immutable releases, so assets freeze
  at creation. A rebuilt deb may not be byte-identical to the one it replaces
  (`dpkg-deb` embeds mtimes); harmless, since the index is re-signed over
  exactly what is deployed, in the same deployment.
- **`spyc-targets`** holds what the release archive carries for the other
  targets, so a server's `spyc` doesn't grow by it. It depends on the one
  `spyc` it was released with (`Depends: spyc (= N.M.P)`): apt moves the two
  together, and a spyc never finds an older release's programs beside it.
- **Its size:** GitHub Pages publishes no site over 1 GB, stable releases are never
  pruned, and each release from 3.1.0 on adds two of these packages. The job
  prints the archive's size and warns over 800 MB.
- **Signing key** — a dedicated RSA-4096 key signs `Release`; its public half is
  published as `KEY.gpg` (what users pin via `signed-by`). The private key +
  passphrase live in the **`apt-publish` protected Environment** (secrets
  `APT_GPG_PRIVATE_KEY` + `APT_GPG_PASSPHRASE`), scoped so only this job — on a
  `v*` tag or `main` — can read them.
- **Operator setup — DONE** (kept for reference / rebuild):
  1. Pages on `spyc` is set to **GitHub Actions** as its source
     (`build_type: workflow`), not a branch.
  2. The `apt-publish` Environment (deployment policy: `v*` tag + `main` branch)
     holds the two `APT_GPG_*` secrets.
  3. The signing key is backed up off-repo (owner's password manager) with a
     revocation certificate.
- **Prerelease ordering:** an rc's deb, which only a dry run builds, is
  tilde-formed (`make deb`'s `DEB_VERSION` does `-`→`~`, e.g. `3.0.0~rc.1`)
  because dpkg sorts `3.0.0-rc.1` ABOVE the final `3.0.0`.

### Rehearsing the channels at rc.1

An rc updates neither the Homebrew tap nor the apt archive: `release.yml`
dispatches neither for a tag with a `-`, a published prerelease skips both, and
both refuse a dispatched rc tag. So the first run of either over a new major's
artifacts would otherwise be its stable tag. Once `release.yml` has published
rc.1, the lead dry-runs both against it:

```sh
gh workflow run homebrew.yml -f tag=v3.0.0-rc.1 -f dry_run=true
gh workflow run apt.yml      -f tag=v3.0.0-rc.1 -f dry_run=true
```

`dry_run` does everything but publish. `homebrew.yml` rewrites the tap's
formula for the tag and prints the diff in its log, and pushes nothing.
`apt.yml` builds and signs the archive a publish would deploy, adding the
rc's own debs, runs the same checks over it, and uploads it as the
`apt-archive-dry-run` workflow artifact instead of deploying it. A failure in
either is a blocker for the stable tag. `scripts/release-channel-mode.sh`
decides publish, dry run or refuse for both.

**Cross-cutting:** `concurrency` groups to cancel superseded runs (already wired
in `ci.yml`); the `apt-publish` environment holds `APT_GPG_PRIVATE_KEY` +
`APT_GPG_PASSPHRASE`, the `homebrew-tap` environment holds the
`HOMEBREW_APP_CLIENT_ID` variable + `HOMEBREW_APP_KEY` secret (org GitHub App). The apt push uses the built-in
`GITHUB_TOKEN` and cosign uses OIDC — no personal tokens stored.

### `cache-cleanup.yml` — reclaim a closed PR's caches — **IMPLEMENTED**
- On `pull_request: closed`, deletes every cache keyed to `refs/pull/N/merge`.
- The Actions cache budget is a **hard 10 GB**, and a cache is scoped to the ref
  that wrote it — so a merged PR's entries are unreadable by anything else and
  are pure dead weight. rust-cache writes ~560 MB (test) + ~320 MB (lint) per
  distinct source state; the sweep that prompted this found ~3 GB held by
  already-merged PRs.
- Over budget GitHub evicts least-recently-used, which takes **main's** caches —
  the ones every new PR restores from. The symptom is cold builds on unrelated
  PRs, with nothing in the log naming the cause.
- Fires on `closed` rather than `merged` so abandoned PRs are reclaimed too.

## 9. Artifacts, signing & distribution

**Target matrix** (already supported by `rust-toolchain.toml` + Makefile):

| Platform | Target triple | Build | Artifact |
|---|---|---|---|
| macOS (Apple Silicon only) | `aarch64-apple-darwin` | native | `spyc-vN.M.P-macos-aarch64.tar.gz` |
| Linux x86_64 | `x86_64-unknown-linux-musl` | static | `spyc-vN.M.P-linux-x86_64.tar.gz` |
| Linux aarch64 | `aarch64-unknown-linux-musl` | static | `spyc-vN.M.P-linux-aarch64.tar.gz` |
| Windows | — | via WSL (use the Linux build) | documented, not a native target |

Each tarball holds `spyc` and `spyc-jar`, which spyc runs each pane tab's
program in and looks for beside itself; the `.deb`s and the Homebrew formula
install the two side by side. Each also carries the other two targets' `spyc`,
`spyc-jar` and `build-info` under `lib/spyc/targets/<triple>/`, which spyc puts on
a remote host of that target (`docs/architecture/remote.md`). The formula
installs them in the keg's `lib/spyc/targets`, and apt has them in `spyc-targets`.

**Checksums:** `SHA256SUMS` (`make dist-checksums`).

**Signing — recommend layering:**
1. **GitHub artifact attestations** (SLSA build provenance, keyless via OIDC) —
   the modern default; verifiable with `gh attestation verify`. Zero key
   management.
2. **Signed `SHA256SUMS`** — cosign keyless (Rekor transparency log) and/or the
   existing `make dist-sign` GPG path (`GPG_KEY`) for users who want a Web-of-
   Trust signature. Document `cosign verify-blob` / `gpg --verify` in INSTALL.

**Distribution channels:**
- **GitHub Releases** — primary; the binaries + checksums + signatures live here.
- **Homebrew tap** — `brew install Tripstack-Corp/tap/spyc` (**live**; works on
  macOS and Linux/Linuxbrew). `homebrew.yml` keeps the formula current.
- **apt repository** — `apt install spyc` on Debian/Ubuntu from the signed
  GitHub-Pages repo (`apt.yml`; amd64 + arm64).
- **`cargo-binstall`** — add the `[package.metadata.binstall]` hints to
  `Cargo.toml` so `cargo binstall spyc` pulls the GitHub artifact (no compile).
- **crates.io** — `cargo install spyc` builds both binaries from the three
  crates the release publishes (§5a).

## 10. GitHub org & repo presentation (Tripstack-Corp)

Two brands coexist and must stay distinct: **spyc is the product** (its mark is
the chili 🌶️, per `BRAND.md`); **Tripstack is the maintainer/publisher** (its
logo lives at the org level and in a "maintained by" line — not as the product
mark).

**Org — `github.com/Tripstack-Corp`:**
- **Profile README** via a `Tripstack-Corp/.github` repo (`profile/README.md`) —
  who Tripstack is, what it ships, links. Carries the **Tripstack logo** + brand
  description.
- **Org avatar** = Tripstack logo; org description + verified domain if available.
- Pin `spyc` once public.

**Repo — `Tripstack-Corp/spyc`:**
- **About:** description = BRAND.md's crate line ("A terminal workspace for coding
  agents, built around a file commander you share"); homepage; **topics:**
  `ai-agent` `claude-code` `cli` `crossterm` `developer-tools`
  `file-commander` `file-manager` `mcp` `ratatui` `rust`
  `terminal` `tui` `vi` `vim` `agent-ide`.
- **Social preview** (1280×640) — the spyc chili on Charcoal with the wordmark,
  palette from BRAND.md.
- **README** — spyc logo at top, badges (CI, latest release, license, platform),
  the positioning line, the install one-liners, a "Maintained by Tripstack"
  footer with the Tripstack logo.
- **Community health files:**
  - `LICENSE` — BSD-3 (final form pending legal, §13.2).
  - `SECURITY.md` — **exists**; add the Supported Versions table + GitHub
    private-reporting link.
  - `CONTRIBUTING.md` — exists; update + add the release/backport workflow.
  - `CODE_OF_CONDUCT.md` — **add** (none today; Contributor Covenant).
  - `.github/ISSUE_TEMPLATE/` (bug + feature) + `PULL_REQUEST_TEMPLATE.md`.
  - `CODEOWNERS` — route reviews to the maintainers.
  - `FUNDING.yml` — optional.
- **Branch protection:** `main` (require `ci.yml`, ≥1 review, linear history);
  `stable/*` + `releng/*` (same + **no force-push**, restrict who can push).
- **Repo settings:** enable Discussions (optional), private vulnerability
  reporting, secret scanning + push protection, Actions with the minimal
  permissions above; default to **squash-merge** (matches the existing
  one-commit-per-shape convention) with a clean title.

## 11. Roles

- **Release Manager (FreeBSD `re@`):** owns the cadence, declares freezes, cuts
  RCs/RELEASEs, approves backports to a frozen `releng/*`. Holds the release
  signing key (or the OIDC config).
- **Security Contact (FreeBSD `so@`):** monitors private vuln reports, drives
  fix + coordinated disclosure + GHSA. Can be the same person at launch; name a
  backup.
- Document both in `SECURITY.md` / `CONTRIBUTING.md` (a handle/alias, not a
  personal name per our conventions).

## 12. One-time launch checklist (public 2.0)

spyc keeps its name and git history — the public launch is publishing the
existing repo, not seeding a clean slate. Ordered to stand the whole thing up:

1. **Decide the public-repo topology (§13.4):** the private
   `Tripstack-Corp/spyc` is canonical — decide whether to flip it public with
   full history intact or curate/squash a seed first (Bitbucket is retired, not
   a fallback record). Then create the supporting repos — `Tripstack-Corp/.github`
   (org profile), `Tripstack-Corp/homebrew-tap`.
2. Set org avatar (Tripstack logo) + profile README + descriptions.
3. **Resolve the remaining launch gates (§13):** license final form +
   maintainer/IP sign-off (§13.1–2, both launch blockers). Dev/CI platform
   (§13.3) is resolved — full GitHub. The homage-line framing (§13.6) is already
   implemented in the README (nominative lineage + disclaimer); confirm and close.
4. Add the remaining workflows — `.github/workflows/{release,snapshot,homebrew}.yml`
   (`ci.yml` + `audit.yml` already exist).
5. Add/refresh community-health files (LICENSE, SECURITY.md Supported-Versions
   table, CONTRIBUTING, add CODE_OF_CONDUCT, issue/PR templates, CODEOWNERS).
6. Repo About: description, homepage, topics; upload the social-preview card.
7. Configure secrets (`GPG_KEY`/`GPG_PASSPHRASE` if GPG; the tap-bump App's
   `HOMEBREW_APP_KEY`, plus its client ID as the variable
   `HOMEBREW_APP_CLIENT_ID`) + Actions permissions
   (`id-token: write` for attestations).
8. Branch protection on `main` (+ `stable/*`, `releng/*` for Stage 2); required
   checks; squash-merge default.
9. Enable Security: private vuln reporting, secret scanning, (optional)
   Dependabot for Actions.
10. **Dry run:** push a throwaway `v0.0.0-rc.1` tag → confirm `release.yml`
    builds all three tarballs, signs, and publishes a pre-release; verify with
    `gh attestation verify` + checksum.
11. Add `[package.metadata.binstall]` to `Cargo.toml`; publish the first Homebrew
    formula; (optional) reserve/publish crates.io.
12. Flip the repo public → cut `v2.0.0` (via the RC → RELEASE cycle, §5) →
    announce.

## 13. Open decisions

1. **License — public-release form:** confirm with legal what Tripstack can
   publish and under which license (currently **BSD-3-Clause** in `Cargo.toml` /
   `.config/deny.toml`). Reconcile a *single* answer across `Cargo.toml` `license`, a
   root `LICENSE` file, `.config/deny.toml`, and BRAND.md. **Launch blocker.**
2. **Maintainer / IP:** confirm Tripstack owns the work and signs off on a public
   OSS release under the company name. **Launch blocker.**
3. **CI / dev platform — RESOLVED (2026-07-02): full move to GitHub.** All dev +
   CI run on `github.com/Tripstack-Corp/spyc` (Actions + `gh`); the repo stays
   private until launch. `bitbucket-pipelines.yml` is retired (archived);
   `ci.yml` + `audit.yml` are ported and live in `.github/workflows/`. `bkt` →
   `gh`; PRs, branch protection, and required checks are GitHub-native.
4. **Public-repo topology:** flip the private, full-history `Tripstack-Corp/spyc`
   public with its history intact (transparent "built from scratch" trail) vs.
   curate/squash a seed first (drop internal planning/review docs + the owner's
   backlog from the public record). Bitbucket is retired, so it is no longer a
   provenance fallback. *(Recommend: carry history if nothing sensitive is in it;
   otherwise curate a seed.)*
5. **crates.io:** publish `spyc` (reserve the name now) or stay source/binary
   install only? *(Recommend: reserve now; publish fast-follow.)*
6. **Public homage-line framing:** the README's "spy + claude = spyc" origin
   reads, to a strict trademark eye, as an admission of derivation from SideFX's
   `spy` (risk assessed **Medium → Negligible**; no registered SideFX mark).
   Decide whether to keep it verbatim, soften to a plain nominative-fair-use
   lineage line (no hybrid-mark construction, add a "not affiliated with Side
   Effects Software or Anthropic" disclaimer), or omit the explicit derivation.
   *(Recommend: keep the spice/`spy-see` story, frame the lineage descriptively,
   add the disclaimer.)*
7. **Cadence:** feature-ready minors vs. time-based? *(Recommend: feature-ready
   at launch, revisit time-based once stable.)*
8. **Signing:** attestations only, + cosign, + GPG? *(Recommend: attestations +
   cosign-signed checksums; GPG optional.)*
9. **Install channels at launch:** Releases + Homebrew + binstall; add `curl|sh`?
   *(Recommend: Releases + Homebrew + binstall for v2.0; script + crates.io
   fast-follow.)*
10. **Native Windows** ever, or WSL-only? *(Recommend: WSL-only; revisit on
    demand.)*
11. **Nightly snapshots** from day one or after launch? *(Recommend: after
    launch.)*
