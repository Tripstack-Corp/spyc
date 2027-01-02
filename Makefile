# spyc — build and distribution
#
# Prerequisites (one-time setup):
#   brew install zig
#   cargo install --locked cargo-zigbuild --version 0.24.0
#   rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
#   rustup target add aarch64-apple-darwin
#
# Quick reference:
#   make              — debug build (fast, for development)
#   make release      — optimized release for current platform
#   make dist         — all platforms → dist/
#   make check        — fmt + clippy + test (CI gate)
#   make install      — copy to ~/.local/bin (run `make release` first)
#   make install-debug — install symbolicated `spyc.debug` for sample/lldb/perf

BINARY   := spyc
# Installed beside spyc, which starts each pane's program in one.
JAR      := spyc-jar
VERSION  := $(shell grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)"/\1/')
DIST_DIR := dist

# ---------- Build directories -----------------------------------------------

# Each checkout builds into a directory of its own under ~/.cache, named for the
# checkout and a hash of its path, so worktrees building at once never share
# cargo's lock or each other's test binaries (a shared target directory puts
# every checkout's at the same path). It overrides CARGO_TARGET_DIR from the
# environment and `[build] target-dir`; SPYC_TARGET_DIR overrides it. For a
# plain cargo, `export CARGO_TARGET_DIR=$(make -s target-dir)` first. CI keeps
# cargo's own `target/`, which its cache restores. BUILD.md, "Build output and
# disk", has the why and the cap below.
SPYC_TARGET_ROOT ?= $(HOME)/.cache/spyc/target
ifdef CI
# Ask cargo rather than assuming, or `make install` silently installs nothing.
# Recursive `=`, so only the rules that need a built binary pay the call.
TARGET_DIR = $(or $(CARGO_TARGET_DIR),$(shell cargo metadata --no-deps --format-version 1 \
  | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])' 2>/dev/null),target)
else
ifeq ($(origin SPYC_TARGET_DIR),undefined)
SPYC_TARGET_DIR := $(SPYC_TARGET_ROOT)/$(notdir $(CURDIR))-$(shell printf '%s' '$(CURDIR)' \
  | { sha256sum 2>/dev/null || shasum -a 256; } | cut -c1-8)
endif
ENV_CARGO_TARGET_DIR := $(if $(filter environment,$(origin CARGO_TARGET_DIR)),$(CARGO_TARGET_DIR))
export CARGO_TARGET_DIR := $(SPYC_TARGET_DIR)
TARGET_DIR = $(SPYC_TARGET_DIR)
endif

# The cap on those directories, applied before every cargo target by
# scripts/cargo_targets.py: a directory whose worktree is gone goes at once, one
# unused for SPYC_TARGET_IDLE_DAYS goes, then the least recently used while they
# total more than SPYC_TARGET_CAP_GIB or the disk has less than
# SPYC_TARGET_MIN_FREE_GIB free. Never this checkout's, one cargo is building in,
# or one used in the last SPYC_TARGET_GRACE_MIN minutes. Sized beside
# fare-forecast's own 40 GiB cap on the same 460 GiB disk.
SPYC_TARGET_CAP_GIB ?= 40
SPYC_TARGET_IDLE_DAYS ?= 2
SPYC_TARGET_GRACE_MIN ?= 60
SPYC_TARGET_MIN_FREE_GIB ?= 20
CARGO_TARGETS = python3 scripts/cargo_targets.py
CARGO_TARGETS_ARGS = --root '$(SPYC_TARGET_ROOT)' --current '$(SPYC_TARGET_DIR)' \
  --cap-gib $(SPYC_TARGET_CAP_GIB) --idle-days $(SPYC_TARGET_IDLE_DAYS) \
  --grace-min $(SPYC_TARGET_GRACE_MIN) --min-free-gib $(SPYC_TARGET_MIN_FREE_GIB)
TARGET_STAMP = $(SPYC_TARGET_DIR)/.spyc-checkout
# A variable, not inline: the comma would split `$(if ...)`'s arguments.
ENV_TARGET_NOTE = note: building in $(SPYC_TARGET_DIR), not CARGO_TARGET_DIR=$(ENV_CARGO_TARGET_DIR) from the environment

# Rust flags shared across release builds.
RELEASE_FLAGS := --locked --release

# ---------- Development -----------------------------------------------------

.PHONY: build
build: target-cap ## Debug build (fast iteration)
	cargo build

.PHONY: run
run: target-cap ## Debug run
	cargo run

# ---------- Quality gate -----------------------------------------------------

.PHONY: check
check: fmt-check lint test test-scripts ## Full quality gate (CI)

# `deny` is deliberately NOT in `check`. `check` is what the pre-commit hook
# runs, and cargo-deny re-fetches the RUSTSEC advisory DB over the network on
# every invocation — slow on every commit, offline-hostile, and the source of two
# concrete incidents: the advisory-DB update inherits the hook's `GIT_DIR` and
# hard-reset the developer's own checked-out branch (see the pre-commit hook and
# AGENTS.md), and it has segfaulted mid-run on CI's Linux runner, failing a PR
# that had nothing to do with dependencies. Supply chain is owned by
# `audit.yml` (weekly + `workflow_dispatch`), which runs this same target.
# Run it by hand any time with `make deny`.

# A pipeline's exit status is its LAST command's, so `make check | tail` reports
# the pager's success and a failed gate reads as green. No target can fix that —
# the pipe lives in the caller's shell. What a target CAN do is put the verdict
# in the output, where a tail will see it.
.PHONY: check-ci
check-ci: ## `check` ending in an unmissable verdict line — safe to pipe
	@if $(MAKE) --no-print-directory check; then \
		$(MAKE) --no-print-directory ignored-tests; \
		echo "=== GATE: PASS ==="; \
	else \
		status=$$?; \
		$(MAKE) --no-print-directory ignored-tests; \
		echo "=== GATE: FAIL (exit $$status) ==="; \
		exit $$status; \
	fi

# The gate's count of ignored tests, read from the source so no test binary is
# missed, naming the ones landed red: each waits for the PR that fixes its
# finding to lift it. A Rust test is ignored with `#[ignore]`, a test of the
# scripts' with `@unittest.skip(`; landed red, either says "red until".
.PHONY: ignored-tests
ignored-tests: ## Count the ignored tests, naming those landed red
	@total=$$(git grep -h -E '^[[:space:]]*(#\[ignore|@unittest\.skip\()' -- '*.rs' 'scripts/*.py' | wc -l | tr -d ' '); \
	red=$$(git grep -h -E '^[[:space:]]*(#\[ignore = |@unittest\.skip\()"red until' -- '*.rs' 'scripts/*.py' | wc -l | tr -d ' '); \
	echo "ignored tests: $$total, $$red of them red until a fix"; \
	git grep -h -E '^[[:space:]]*(#\[ignore = |@unittest\.skip\()"red until' -- '*.rs' 'scripts/*.py' \
		| sed -E 's/^[[:space:]]*(#\[ignore = |@unittest\.skip\()"(.*)"[])]/  - \2/'

# `--locked` on test/lint/build forbids implicit Cargo.lock changes —
# CI and dev builds use the committed lockfile or fail loudly.
.PHONY: test
test: target-cap ## Run all tests (--workspace: spyc-vt-sys is a member and must be gated too)
	cargo test --locked --workspace --all-targets
	$(MAKE) --no-print-directory test-jar-differ

# CI's Linux tests run `test` in parts, side by side (scripts/test-shard.sh):
# `make test-shard SHARD=docs|guards|remote|lib-slow|lib-harness|lib-app|lib-rest` or
# `programs-sessions|programs-rest`, or `lib` and `programs` for all of theirs in one
# run. `programs-rest` and `programs` end with test-jar-differ, as `test` does.
# `test-shards-check` fails unless the parts hold each test once.
.PHONY: test-shard test-shards-check
test-shard: target-cap ## Run one part of the tests (SHARD=docs|guards|remote|lib|programs, or a part of the last two), as CI does
	scripts/test-shard.sh $(SHARD)
	$(if $(filter programs programs-rest,$(SHARD)),$(MAKE) --no-print-directory test-jar-differ)

test-shards-check: target-cap ## Check that CI's parts hold each test of `make test` once
	scripts/test-shard.sh --check

# Upgrades both ways between this jar and one built to differ (wire and blob
# version 2, a frame version 1 doesn't know), built apart so the feature never
# reaches this build's own jar.
.PHONY: test-jar-differ
test-jar-differ: ## Upgrade tests against a jar built to differ (part of make test)
	cargo build --locked --bin spyc-jar --features spyc-jar/differ --target-dir $(TARGET_DIR)/differ
	SPYC_JAR_DIFFER_BIN=$(TARGET_DIR)/differ/debug/spyc-jar cargo test --locked --test jar_differ -- --include-ignored
	SPYC_JAR_DIFFER_BIN=$(TARGET_DIR)/differ/debug/spyc-jar cargo test --locked --test jar_compat -- --include-ignored

# Every release's spyc and spyc-jar from 3.0.0-rc.1 on, rcs included, beside
# this build (tests/jar_compat.rs, with SPYC_OLD_BIN and SPYC_JAR_OLD_BIN naming
# them). scripts/jar_fixtures.py fetches each from its release's tarball into
# the build directory once; a release tag with no release, or a tarball it can't
# have, fails the run. With no release yet it runs the tests once against this
# build's own. Needs `gh` and the network. CI runs it on Linux and macOS.
.PHONY: test-jar-compat
test-jar-compat: target-cap ## Drive each released spyc and spyc-jar (3.0.0-rc.1 on) with this build (needs gh)
	cargo build --locked --bin spyc-jar --features spyc-jar/differ --target-dir $(TARGET_DIR)/differ
	python3 scripts/jar_fixtures.py --cache $(TARGET_DIR)/jar-fixtures --differ $(TARGET_DIR)/differ/debug/spyc-jar

.PHONY: lint
lint: target-cap ## Clippy with pedantic + nursery
	cargo clippy --locked --workspace --all-targets -- -D warnings

# Clippy for the Linux target, runnable from macOS via zig as the C
# cross-compiler (cargo-zigbuild's `zig cc` wrapper rewrites the Rust
# target triple into zig's format so zstd-sys et al. build). This is the
# only way to lint `cfg(target_os = "linux")` code — e.g. clipboard.rs's
# wl-copy/xclip path — from a Mac: the host clippy compiles that code
# *out*, so OS-gated lints slip past `make check` and only fail in CI
# (which lints on Linux). Run this before pushing anything that touches
# platform-gated code. Needs the one-time setup at the top of this file.
LINUX_LINT_TARGET := x86_64-unknown-linux-musl

.PHONY: lint-linux
lint-linux: target-cap ## Clippy for the Linux target (catches OS-gated lints; needs zig + cargo-zigbuild)
	@command -v cargo-zigbuild >/dev/null 2>&1 || { \
		echo "cargo-zigbuild not found — install with: cargo install cargo-zigbuild"; \
		exit 1; \
	}
	CC_x86_64_unknown_linux_musl="cargo-zigbuild zig cc --" \
	CXX_x86_64_unknown_linux_musl="cargo-zigbuild zig c++ --" \
	CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="cargo-zigbuild zig cc --" \
	cargo clippy --locked --all-targets --target $(LINUX_LINT_TARGET) -- -D warnings

# actionlint parses every workflow and runs shellcheck over each `run:` block —
# the half that matters here, since the release-critical workflows are mostly
# bash and CI never executes them (apt.yml fires on release, not on a PR).
#
# The shellcheck probe below is load-bearing, not politeness: with no shellcheck
# on PATH actionlint does not warn, it silently drops the integration and exits
# 0. Measured on this tree — the one real finding vanished and the run went
# green. A gate that checks almost nothing while reporting success is the
# failure mode src/guard_support.rs exists to document.
.PHONY: lint-workflows
lint-workflows: ## Lint .github/workflows (actionlint + shellcheck over every `run:` block)
	@command -v actionlint >/dev/null 2>&1 || { \
		echo "actionlint not found — install with: brew install actionlint"; \
		exit 1; \
	}
	@command -v shellcheck >/dev/null 2>&1 || { \
		echo "shellcheck not found — actionlint would silently skip every run: block and exit 0."; \
		echo "  install with: brew install shellcheck  (CI pins 0.11.0 — findings differ by version)"; \
		exit 1; \
	}
	@actionlint --version | head -1 | sed 's/^/actionlint /'
	@shellcheck --version | sed -n 's/^version: /shellcheck /p'
	actionlint -no-color

.PHONY: fmt
fmt: ## Format code
	cargo fmt --all

.PHONY: fmt-check
fmt-check: ## Check formatting without modifying
	cargo fmt --all -- --check

.PHONY: vendor-ghostty
vendor-ghostty: ## Rebuild spyc-vt-sys's vendored libghostty-vt archives at the pinned commit
	@# Out-of-band on purpose: the archives are committed so that `cargo install
	@# spyc` needs no Zig, no network and no git for this crate. Run this only on
	@# a deliberate pin bump, and follow it with the full harness re-run that
	@# `spyc-vt-sys/src/pin.rs` (BUMP_POLICY) describes. Linux only: see
	@# `vendor-ghostty-container` for a Mac.
	@if [ "$$(uname -s)" != Linux ]; then \
		echo "build the archives on Linux; from a Mac: make vendor-ghostty-container"; \
		exit 1; \
	fi
	@command -v zig >/dev/null 2>&1 || { \
		echo "zig not found. The pin needs exactly zig $$(cat crates/spyc-vt-sys/REQUIRED_ZIG)"; \
		echo "  ghostty's requireZig compares major.minor for EQUALITY, not as a floor."; \
		exit 1; \
	}
	@have=$$(zig version); want=$$(cat crates/spyc-vt-sys/REQUIRED_ZIG); \
	if [ "$$have" != "$$want" ]; then \
		echo "zig $$have found, but the pin requires exactly $$want"; \
		echo "  a newer zig is REJECTED by ghostty's build, not tolerated"; \
		exit 1; \
	fi
	scripts/vendor-ghostty.sh

.PHONY: vendor-ghostty-container
vendor-ghostty-container: ## Run vendor-ghostty in a Linux container (podman or docker), e.g. from a Mac
	scripts/vendor-ghostty-container.sh

.PHONY: deny
deny: ## Supply-chain checks: advisories, licenses, sources, bans (cargo-deny)
	@command -v cargo-deny >/dev/null 2>&1 || { \
		echo "cargo-deny not found — install with: cargo install cargo-deny --locked"; \
		exit 1; \
	}
	cargo deny --all-features check --config .config/deny.toml

# What `cargo publish` does at a tag, without publishing: package the three
# crates, then build each from its own tarball (spyc against spyc-vt-sys's and
# spyc-jar's, through cargo's temporary local registry). A file the build needs but the package
# leaves out (#426) or a dependency crates.io can't resolve (#490) fails here
# instead of on the release. Needs network for the crates.io index. Refuses an
# uncommitted tree unless ALLOW_DIRTY=1.
.PHONY: package-check
package-check: target-cap ## Package the crates and build them from the tarballs, as `cargo publish` will (ALLOW_DIRTY=1 for a dirty tree)
	cargo package --locked --workspace $(if $(ALLOW_DIRTY),--allow-dirty)

# Re-record the README demo GIFs. On-demand: each one drives a real spyc for
# ~20-30s, so this is minutes of wall clock, not a gate step.
#
# They record the RELEASE binary from this tree, never whatever `spyc` is
# installed — a demo must show the code it ships beside. TAPE=<name> re-records
# one; bare `make demos` does the hero, all five tour loops and the agents clip.
# The tapes drive spyc through vhs and ttyd. The hero (spyc.tape) records in
# THIS repo — its stand-in answers with real spyc paths — so it takes only the
# fixture's private HOME. The agents clip is filmed through tui-test by
# docs/assets/demo/agents/demo.py and rendered with agg.
#
# Not recordable here, by design of the medium: an inline image (ttyd/xterm.js
# has no graphics protocol, so spyc correctly draws nothing) and the desktop
# notification (an OS popup outside the terminal). The in-terminal half of the
# "an agent needs you" cue — the red dot and the spice-heat border pulse — is
# in demo-agents.gif.
.PHONY: demos
demos: ## Re-record the README demo GIFs (vhs; agents needs tui-test, agg, rmatrix; TAPE=spyc|pager|vsplit|lua|review|agents for one)
	@test -x $(TARGET_DIR)/release/spyc || { \
		echo "no release binary — run: cargo build --release"; \
		exit 1; \
	}
	@for tape in $(or $(TAPE),spyc pager vsplit lua review agents); do \
		echo "── recording $$tape ──"; \
		if [ "$$tape" = agents ]; then \
			python3 docs/assets/demo/agents/demo.py --binary "$(abspath $(TARGET_DIR))/release/spyc" \
				--gif docs/assets/demo-agents.gif || exit 1; \
		else \
			command -v vhs >/dev/null 2>&1 || { echo "vhs not found — install with: brew install vhs"; exit 1; }; \
			PATH="$(abspath $(TARGET_DIR))/release:$$PATH" vhs docs/assets/demo/$$tape.tape || exit 1; \
		fi; \
	done

# A tab's moves in random orders over real jars and stand-in programs
# (src/app/harness_tests/never_twice/random_orders.rs); `make test` plays
# forty. `FROM` is the first seed: a night's run goes on from the last one's.
.PHONY: random-orders
random-orders: target-cap ## Play many random orders of tab moves (NOT in `check`). ORDERS=1000, FROM=1, AT_ONCE=10, LONG=14
	cargo build --locked --bin spyc-jar
	SPYC_ORDERS=$(or $(ORDERS),1000) SPYC_ORDERS_FROM=$(or $(FROM),1) \
	SPYC_ORDERS_AT_ONCE=$(or $(AT_ONCE),10) SPYC_ORDERS_LONG=$(or $(LONG),14) \
		cargo test --locked --lib many_random_orders_keep_every_promise -- --ignored --nocapture

.PHONY: fuzz
fuzz: target-cap ## Coverage-guided fuzz (needs nightly + cargo-fuzz; on-demand, NOT in `check`). TARGET=archive_container|archive_name|dsl_parse|render_markdown|highlight|jar_frame|jar_handover|jar_start|jar_handover_lines|pane_engine|taskfile_make|word_wrap|expand_path|expand_percent, FUZZ_SECS=N, FUZZ_TOOLCHAIN=nightly-YYYY-MM-DD, FUZZ_TRIPLE=<host triple>.
	@command -v cargo-fuzz >/dev/null 2>&1 || { \
		echo "cargo-fuzz not found — install with: cargo install cargo-fuzz"; \
		exit 1; \
	}
	@rustup toolchain list | grep -q nightly || { \
		echo "nightly toolchain not found — install with: rustup toolchain install nightly"; \
		exit 1; \
	}
        # Seed from the committed inputs before every run. The corpus itself is
        # gitignored (CI restores it from cache), so without this a fresh clone
        # — and every first CI run after a cache miss — would start from nothing
        # and have to rediscover shapes we already know matter.
	@if [ -d "fuzz/seeds/$(or $(TARGET),dsl_parse)" ]; then \
		mkdir -p "fuzz/corpus/$(or $(TARGET),dsl_parse)"; \
		cp -n fuzz/seeds/$(or $(TARGET),dsl_parse)/* \
			"fuzz/corpus/$(or $(TARGET),dsl_parse)/" 2>/dev/null || true; \
	fi
        # fuzz/ is a workspace of its own, its lockfile ignored by git. The
        # root's lockfile, copied in, keeps every crate the targets share with
        # spyc at the version the gate tested, so only what fuzzing adds is
        # resolved, and a fresh resolve never meets a dependency too new for
        # the registry's minimum publish age.
	@cp Cargo.lock fuzz/Cargo.lock
	cargo +$(or $(FUZZ_TOOLCHAIN),nightly) fuzz run \
		$(if $(FUZZ_TRIPLE),--target $(FUZZ_TRIPLE),) $(or $(TARGET),dsl_parse) \
		-- -max_total_time=$(or $(FUZZ_SECS),30)

# ---------- Release builds ---------------------------------------------------

.PHONY: release
release: target-cap ## Optimized release for the current platform
	@echo "building $(BINARY) v$(VERSION) (release — final crate is the linker, may take a moment)…"
	cargo build $(RELEASE_FLAGS)
	@echo "→ $(TARGET_DIR)/release/$(BINARY)"
	@ls -lh $(TARGET_DIR)/release/$(BINARY)

.PHONY: release-debug
release-debug: target-cap ## Optimized build with debug symbols (for `sample`, `lldb`, `perf`)
	@echo "building $(BINARY) v$(VERSION) (release-debug — symbols included)…"
	cargo build --locked --profile release-debug
	@echo "→ $(TARGET_DIR)/release-debug/$(BINARY)"
	@ls -lh $(TARGET_DIR)/release-debug/$(BINARY)

# --- Changelog & release tagging (git-cliff) ---------------------------------
# CHANGELOG.md is git-cliff-generated (releases before 2.0.0 are frozen in
# docs/changelog/1.x.md). `make changelog` PREVIEWS the pending section.
#
# Releasing is TWO steps because `main` only takes PRs — a single
# bump-commit-and-tag target would put the tag on a release-branch commit that
# the squash-merge then orphans, leaving the tag pointing at a commit outside
# `main`'s history:
#
#   1. `make release-prep VERSION=x.y.z` on a release branch — strips `main`'s
#      `-CURRENT` suffix down to the real version, prepends the changelog
#      section, commits. Open that as a PR and merge it.
#   2. `make release-tag VERSION=x.y.z` on `main` after the merge — verifies the
#      merged commit really is that version, then tags it.
#
# All LOCAL / release-time — none of this runs in `make check` or CI.

.PHONY: changelog
changelog: ## Preview the pending (unreleased) CHANGELOG section: commits since the last stable tag
	@command -v git-cliff >/dev/null 2>&1 || { echo "git-cliff MISSING — brew install git-cliff"; exit 1; }
	@git cliff --config .config/cliff.toml --unreleased

# spyc-jar takes spyc's version, and spyc asks for exactly it (`=`), so an rc
# publishes a prerelease of both and `cargo install spyc` builds its own
# release's jar. This moves all three lines; release-prep runs it, and so does
# the PR that opens the next `-CURRENT` (then `cargo update -p spyc -p
# spyc-jar`). scripts/test_jar_version_lockstep.py fails while they differ.
.PHONY: set-version
set-version: ## Set spyc's and spyc-jar's version, VERSION=x.y.z[-pre] (then cargo update -p spyc -p spyc-jar)
	@test "$(origin VERSION)" = "command line" || { echo "usage: make set-version VERSION=x.y.z[-pre]"; exit 1; }
	@echo "$(VERSION)" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$$' || { echo "VERSION must be x.y.z or x.y.z-pre (got '$(VERSION)')"; exit 1; }
	@tmp=$$(mktemp); sed -e 's/^version = ".*"/version = "$(VERSION)"/' \
		-e 's/^$(JAR) = { version = "=[^"]*"/$(JAR) = { version = "=$(VERSION)"/' Cargo.toml > $$tmp && mv $$tmp Cargo.toml
	@tmp=$$(mktemp); sed 's/^version = ".*"/version = "$(VERSION)"/' crates/$(JAR)/Cargo.toml > $$tmp && mv $$tmp crates/$(JAR)/Cargo.toml
	@grep -q '^$(JAR) = { version = "=$(VERSION)"' Cargo.toml || { echo "Cargo.toml has no '$(JAR) = { version = \"=…\"' line to move"; exit 1; }

# A release VERSION is `x.y.z`, or a prerelease `x.y.z-rc.N` (`-alpha.N` and
# `-beta.N` too: the suffixes release.yml publishes as a GitHub pre-release). A
# prerelease gets no CHANGELOG section of its own: .config/cliff.toml's `tag_pattern`
# skips its tag, so the final release's section covers the whole cycle.
.PHONY: release-prep
release-prep: ## Step 1 of 2, on a release branch: VERSION=x.y.z or x.y.z-rc.N → set version, prepend changelog (stable only), commit (then PR it)
	@test "$(origin VERSION)" = "command line" || { echo "usage: make release-prep VERSION=x.y.z (VERSION defaults to the Cargo.toml value, so it must be passed explicitly)"; exit 1; }
	@echo "$(VERSION)" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$$' || { echo "VERSION must be x.y.z or a prerelease x.y.z-rc.N (got '$(VERSION)') — a release drops any -CURRENT suffix"; exit 1; }
	@command -v git-cliff >/dev/null 2>&1 || { echo "git-cliff MISSING — brew install git-cliff"; exit 1; }
	@test -z "$$(git status --porcelain)" || { echo "working tree not clean — commit or stash first"; exit 1; }
	@test "$$(git rev-parse --abbrev-ref HEAD)" != "main" || { echo "refusing to prepare a release on main — main takes PRs only; branch first (e.g. chore/release-$(VERSION))"; exit 1; }
	@git rev-parse "v$(VERSION)" >/dev/null 2>&1 && { echo "tag v$(VERSION) already exists"; exit 1; } || true
	@echo "→ setting version to $(VERSION)…"
	@$(MAKE) --no-print-directory set-version VERSION=$(VERSION)
	cargo update -p $(BINARY) -p $(JAR)
	@case "$(VERSION)" in \
	  *-*) echo "→ a prerelease: no CHANGELOG section" ;; \
	  *)   echo "→ prepending its CHANGELOG section…" && \
	       git cliff --config .config/cliff.toml --unreleased --tag v$(VERSION) --prepend CHANGELOG.md ;; \
	esac
	git add Cargo.toml crates/spyc-jar/Cargo.toml Cargo.lock CHANGELOG.md
	git commit -m "chore(release): v$(VERSION)"
	@echo "✓ prepared v$(VERSION) on $$(git rev-parse --abbrev-ref HEAD). Next:"
	@echo "    git push -u origin HEAD && gh pr create --title 'chore(release): v$(VERSION)'"
	@echo "    # after it merges, on main: make release-tag VERSION=$(VERSION)"

.PHONY: release-tag
release-tag: ## Step 2 of 2, on main after the release PR merged: VERSION=x.y.z or x.y.z-rc.N → verify + tag (push yourself)
	@test "$(origin VERSION)" = "command line" || { echo "usage: make release-tag VERSION=x.y.z (VERSION defaults to the Cargo.toml value, so it must be passed explicitly)"; exit 1; }
	@echo "$(VERSION)" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$$' || { echo "VERSION must be x.y.z or a prerelease x.y.z-rc.N (got '$(VERSION)')"; exit 1; }
	@test -z "$$(git status --porcelain)" || { echo "working tree not clean — commit or stash first"; exit 1; }
	@test "$$(git rev-parse --abbrev-ref HEAD)" = "main" || { echo "refusing to tag off main (on $$(git rev-parse --abbrev-ref HEAD)) — the tag must land on main's merged release commit"; exit 1; }
	@git rev-parse "v$(VERSION)" >/dev/null 2>&1 && { echo "tag v$(VERSION) already exists"; exit 1; } || true
	@# The release PR is what sets the version, so a mismatch here means it has
	@# not merged yet (or main is still on its -CURRENT suffix).
	@test "$(VERSION)" = "$$(grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)"/\1/')" || { echo "Cargo.toml says '$$(grep '^version' Cargo.toml | head -1 | sed 's/.*\"\(.*\)\".*/\1/')', not '$(VERSION)' — run release-prep on a branch and merge that PR first"; exit 1; }
	@test "$(VERSION)" = "$$(sed -n 's/^version = "\(.*\)"/\1/p' crates/spyc-jar/Cargo.toml)" || { echo "crates/spyc-jar/Cargo.toml isn't at $(VERSION): spyc-jar takes spyc's version (make set-version)"; exit 1; }
	@case "$(VERSION)" in *-*) ;; *) grep -q '^## \[$(VERSION)\]' CHANGELOG.md || { echo "CHANGELOG.md has no [$(VERSION)] section — merge the release-prep PR first"; exit 1; } ;; esac
	@git fetch -q origin main && test "$$(git rev-parse HEAD)" = "$$(git rev-parse origin/main)" || { echo "HEAD is not origin/main — pull first so the tag lands on the merged commit"; exit 1; }
	git tag v$(VERSION)
	@echo "✓ tagged v$(VERSION) at $$(git rev-parse --short HEAD). Push it to publish:"
	@echo "    git push origin v$(VERSION)"
	@case "$(VERSION)" in \
	  *-*) echo "  main stays at $(VERSION) through the soak; the next rc, or the release, is another release-prep PR." ;; \
	  *)   echo "  then open a PR setting main's version to the next minor + '-CURRENT'." ;; \
	esac

# --- macOS ---

.PHONY: release-macos-arm
release-macos-arm: target-cap ## macOS Apple Silicon (aarch64)
	cargo build $(RELEASE_FLAGS) --target aarch64-apple-darwin
	@echo "→ $(TARGET_DIR)/aarch64-apple-darwin/release/$(BINARY)"

.PHONY: release-macos
release-macos: release-macos-arm ## macOS Apple Silicon tarball (aarch64 only; Intel is not supported)
	@mkdir -p $(DIST_DIR)
	install -m 0755 $(TARGET_DIR)/aarch64-apple-darwin/release/$(BINARY) $(DIST_DIR)/$(BINARY)-macos-aarch64
	install -m 0755 $(TARGET_DIR)/aarch64-apple-darwin/release/$(JAR) $(DIST_DIR)/$(JAR)-macos-aarch64
	@echo "→ $(DIST_DIR)/$(BINARY)-macos-aarch64, $(DIST_DIR)/$(JAR)-macos-aarch64"
	@ls -lh $(DIST_DIR)/$(BINARY)-macos-aarch64
	@file $(DIST_DIR)/$(BINARY)-macos-aarch64

# --- Linux (static, musl) ---

# rustc 1.100 passes `--fix-cortex-a53-843419` when linking aarch64-musl, and
# cargo-zigbuild before 0.23 hands it to `zig cc`, which rejects it (#1154).
# release.yml pins the version; this stops an older local install with that
# reason instead of a linker error.
ZIGBUILD_MIN := 0.23.0

.PHONY: zigbuild-check
zigbuild-check:
	@have=$$(cargo-zigbuild --version 2>/dev/null | awk '{print $$2}'); \
	if [ -z "$$have" ]; then \
		echo "cargo-zigbuild not found — install with: cargo install --locked cargo-zigbuild --version 0.24.0"; exit 1; \
	fi; \
	if [ "$$(printf '%s\n%s\n' "$(ZIGBUILD_MIN)" "$$have" | sort -V | head -1)" != "$(ZIGBUILD_MIN)" ]; then \
		echo "cargo-zigbuild $$have is older than $(ZIGBUILD_MIN): it can't link aarch64-musl under rustc 1.100 (#1154)"; \
		echo "  cargo install --locked cargo-zigbuild --version 0.24.0"; exit 1; \
	fi

# `ulimit -n 8192`: zig's linker opens an fd per object file (250+ for spyc),
# so the final link dies with `ProcessFdQuotaExceeded` under macOS's 256-fd
# default soft limit — which bites when a musl build is invoked from a
# context that didn't raise it (e.g. spyc's own `!` shell). Raise it on the
# same shell line as the build so it applies to that subshell.
.PHONY: release-linux-x86
release-linux-x86: target-cap zigbuild-check ## Linux x86_64 (static, musl)
	@# Touch the main source so zigbuild always recompiles spyc itself
	@# (zigbuild cache is separate from cargo build and can go stale).
	@touch src/main.rs
	ulimit -n 8192; cargo zigbuild $(RELEASE_FLAGS) --target x86_64-unknown-linux-musl
	@echo "→ $(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(BINARY)"
	@ls -lh $(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(BINARY)

.PHONY: release-linux-arm
release-linux-arm: target-cap zigbuild-check ## Linux aarch64 (static, musl)
	@touch src/main.rs
	ulimit -n 8192; cargo zigbuild $(RELEASE_FLAGS) --target aarch64-unknown-linux-musl
	@echo "→ $(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(BINARY)"
	@ls -lh $(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(BINARY)

# ---------- Distribution -----------------------------------------------------

.PHONY: dist
dist: release-macos release-linux-x86 release-linux-arm ## Build all platforms → dist/
	@mkdir -p $(DIST_DIR)
	cp $(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(BINARY) \
		$(DIST_DIR)/$(BINARY)-linux-x86_64
	cp $(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(BINARY) \
		$(DIST_DIR)/$(BINARY)-linux-aarch64
	cp $(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(JAR) \
		$(DIST_DIR)/$(JAR)-linux-x86_64
	cp $(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(JAR) \
		$(DIST_DIR)/$(JAR)-linux-aarch64
	@echo ""
	@echo "=== dist/ ==="
	@ls -lh $(DIST_DIR)/
	@echo ""
	@echo "Verify static linking (Linux):"
	@file $(DIST_DIR)/$(BINARY)-linux-x86_64
	@file $(DIST_DIR)/$(BINARY)-linux-aarch64

# Release binary sizes against scripts/binary-size-budgets (#933): this
# machine's shipped binaries, built as a release builds them. BUILD.md,
# "Release binary size", says how to raise a budget.
SIZE_HOST := $(shell uname -s)-$(shell uname -m)
.PHONY: size-check
size-check: ## Build this machine's release binaries and hold each to its size budget
ifneq ($(filter Darwin-%,$(SIZE_HOST)),)
	@$(MAKE) --no-print-directory release-macos
	scripts/binary-size.sh \
		spyc-macos-aarch64=$(DIST_DIR)/$(BINARY)-macos-aarch64 \
		spyc-jar-macos-aarch64=$(DIST_DIR)/$(JAR)-macos-aarch64
else ifeq ($(SIZE_HOST),Linux-x86_64)
	@$(MAKE) --no-print-directory release-linux-x86
	scripts/binary-size.sh \
		spyc-linux-x86_64=$(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(BINARY) \
		spyc-jar-linux-x86_64=$(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(JAR)
else ifeq ($(SIZE_HOST),Linux-aarch64)
	@$(MAKE) --no-print-directory release-linux-arm
	scripts/binary-size.sh \
		spyc-linux-aarch64=$(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(BINARY) \
		spyc-jar-linux-aarch64=$(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(JAR)
else
	@echo "size-check: no shipped binaries are built on $(SIZE_HOST)"; exit 1
endif

.PHONY: dist-checksums
dist-checksums: dist ## Generate SHA-256 checksums
	cd $(DIST_DIR) && shasum -a 256 $(BINARY)-* > checksums-sha256.txt
	@cat $(DIST_DIR)/checksums-sha256.txt

# Detached GPG signature on the checksums file. Verifying users run:
#   gpg --verify checksums-sha256.txt.asc checksums-sha256.txt
# then `shasum -a 256 -c checksums-sha256.txt`. The maintainer's key
# fingerprint is published in SECURITY.md.
GPG_KEY ?=
.PHONY: dist-sign
dist-sign: dist-checksums ## GPG-sign the checksums file (set GPG_KEY=<id> to choose a key)
	@command -v gpg >/dev/null 2>&1 || { echo "gpg not found"; exit 1; }
	cd $(DIST_DIR) && rm -f checksums-sha256.txt.asc && \
		gpg --detach-sign --armor $(if $(GPG_KEY),--local-user $(GPG_KEY),) checksums-sha256.txt
	@echo "✓ signature written to $(DIST_DIR)/checksums-sha256.txt.asc"

# The notices of everything built into the programs of every target, which each
# release archive and .deb carries. Without the network: it needs every crate's
# source in cargo's registry, where `cargo fetch --locked` puts them.
.PHONY: licences
licences: ## Write the licence notices of what is built in → dist/THIRD-PARTY-LICENSES
	python3 scripts/licence_notices.py --out $(DIST_DIR)/THIRD-PARTY-LICENSES

# ---------- Debian packages --------------------------------------------------

# Wrap an already-built static-musl binary in a .deb. `dpkg-deb` is Linux-only
# (on macOS: `brew install dpkg`). Build the target binary first
# (`make release-linux-x86` / `release-linux-arm`) — these targets PACKAGE an
# existing binary rather than rebuild, so the release pipeline reuses the
# artifacts it already produced. Output → dist/spyc_<version>_<arch>.deb.
DEB_MAINTAINER ?= Derek Marshall <derek.marshall@tripstack.com>

# dpkg orders `2.0.0-rc.4` ABOVE the final `2.0.0` (a `-` starts the Debian
# revision, and having one outranks having none). The tilde form `2.0.0~rc.4`
# sorts a prerelease correctly BELOW `2.0.0`, so rc debs never block the stable
# upgrade. `-` → `~` (a no-op for a final `X.Y.Z`, which has no `-`).
DEB_VERSION := $(subst -,~,$(VERSION))

# Where THIRD-PARTY-LICENSES is: `make licences` writes it to dist/, where one
# of another Cargo.lock is refused, and apt.yml names the folder it unpacked the
# release's own into.
NOTICES ?= $(DIST_DIR)

# A package's licences go in its copyright file, uncompressed (Debian policy
# 12.5): spyc's own, then those of what is built in. $(1) is the package's tree,
# $(2) its name. A release from before 3.1.0 carries no notices, and apt.yml
# rebuilds its deb with spyc's own licence alone.
define deb_copyright
doc="$(1)/usr/share/doc/$(2)"; mkdir -p "$$doc"; \
{ printf 'spyc, from https://github.com/Tripstack-Corp/spyc\n\n'; cat LICENSE; } > "$$doc/copyright"; \
if [ -s "$(NOTICES)/THIRD-PARTY-LICENSES" ]; then \
	python3 scripts/release_archives.py notices "$(NOTICES)" $(if $(filter file,$(origin NOTICES)),,--of-a-release) || exit 1; \
	{ echo; cat "$(NOTICES)/THIRD-PARTY-LICENSES"; } >> "$$doc/copyright"; \
else \
	case "$(VERSION)" in \
		0.*|1.*|2.*|3.0.*) ;; \
		*) echo "missing or empty: $(NOTICES)/THIRD-PARTY-LICENSES: run make licences first"; exit 1 ;; \
	esac; \
fi; \
chmod 0644 "$$doc/copyright"
endef

.PHONY: deb-x86
deb-x86: ## Package the built Linux x86_64 spyc and spyc-jar → dist/spyc_<version>_amd64.deb
	@$(MAKE) --no-print-directory _deb ARCH=amd64 \
		SRC=$(TARGET_DIR)/x86_64-unknown-linux-musl/release/$(BINARY)

.PHONY: deb-arm
deb-arm: ## Package the built Linux aarch64 spyc and spyc-jar → dist/spyc_<version>_arm64.deb
	@$(MAKE) --no-print-directory _deb ARCH=arm64 \
		SRC=$(TARGET_DIR)/aarch64-unknown-linux-musl/release/$(BINARY)

.PHONY: deb
deb: deb-x86 deb-arm ## Package both Linux .debs (binaries must already be built)

# The other targets' programs, for a remote host of theirs, are a package of
# their own: `spyc-targets` puts what a release archive carries in its
# lib/spyc/targets where /usr/bin/spyc looks, and most installs do without its
# size. It depends on the very spyc it was released with, so apt upgrades the
# two together. TARGETS_* name each archive's unpacked lib/spyc/targets.
TARGETS_AMD64 ?= targets-x86_64
TARGETS_ARM64 ?= targets-aarch64

.PHONY: deb-targets
deb-targets: ## Package the other targets' programs from unpacked release archives → dist/spyc-targets_<version>_<arch>.deb
	@$(MAKE) --no-print-directory _deb-targets ARCH=amd64 TARGETS=$(TARGETS_AMD64)
	@$(MAKE) --no-print-directory _deb-targets ARCH=arm64 TARGETS=$(TARGETS_ARM64)

# A release from before 3.1.0 carries none, and gets no such package. xz, not
# the runner's own choice: it is smaller here, and every dpkg reads it.
.PHONY: _deb-targets
_deb-targets:
	@if [ ! -d "$(TARGETS)" ]; then \
		case "$(VERSION)" in \
			0.*|1.*|2.*|3.0.*) echo "spyc $(VERSION) carries no other target: no spyc-targets package"; exit 0 ;; \
			*) echo "missing $(TARGETS): spyc $(VERSION) carries the other targets' programs"; exit 1 ;; \
		esac; \
	fi; \
	set -e; tree="$(DIST_DIR)/deb-targets-$(ARCH)"; \
	command -v dpkg-deb >/dev/null 2>&1 || { echo "dpkg-deb not found (Linux, or 'brew install dpkg')"; exit 1; }; \
	rm -rf "$$tree"; mkdir -p "$$tree/DEBIAN"; found=0; \
	for from in "$(TARGETS)"/*/; do \
		triple=$$(basename "$$from"); to="$$tree/usr/lib/spyc/targets/$$triple"; mkdir -p "$$to"; \
		for f in spyc spyc-jar build-info; do \
			test -f "$$from$$f" || { echo "missing $$from$$f"; exit 1; }; \
		done; \
		install -m 0755 "$$from/spyc" "$$from/spyc-jar" "$$to/"; \
		install -m 0644 "$$from/build-info" "$$to/"; found=$$((found + 1)); \
	done; \
	test "$$found" -eq 2 || { echo "$(TARGETS) holds $$found targets, not the other two"; exit 1; }; \
	$(call deb_copyright,$$tree,$(BINARY)-targets); \
	printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: %s\nDepends: spyc (= %s)\nSection: utils\nPriority: optional\nHomepage: https://github.com/Tripstack-Corp/spyc\nDescription: spyc for remote hosts of another system\n The spyc and spyc-jar that spyc puts on a remote host whose system or\n processor is not this machine'"'"'s.\n' \
		"$(BINARY)-targets" "$(DEB_VERSION)" "$(ARCH)" "$(DEB_MAINTAINER)" "$(DEB_VERSION)" > "$$tree/DEBIAN/control"; \
	dpkg-deb -Zxz --build --root-owner-group "$$tree" "$(DIST_DIR)/$(BINARY)-targets_$(DEB_VERSION)_$(ARCH).deb"; \
	rm -rf "$$tree"; ls -lh "$(DIST_DIR)/$(BINARY)-targets_$(DEB_VERSION)_$(ARCH).deb"

# apt.yml runs this against the gh-pages checkout on every publish, so the repo
# self-maintains. Exposed here to inspect the policy against a local checkout of
# gh-pages without publishing: `make apt-prune-check APT_REPO=../spyc-gh-pages`.
APT_REPO ?=
.PHONY: apt-prune-check
apt-prune-check: ## Dry-run the apt prerelease pruning (set APT_REPO=<gh-pages checkout>)
	@test -n "$(APT_REPO)" || { echo "usage: make apt-prune-check APT_REPO=<dir>"; exit 1; }
	@./scripts/prune-apt-repo.sh --dry-run "$(APT_REPO)"

# Internal: build one .deb from $(SRC) for $(ARCH). Fails clearly if the binary
# is missing, or spyc-jar beside it for a version that ships one — build them
# with the matching release-linux-* target first.
.PHONY: _deb
_deb:
	@test -f "$(SRC)" || { echo "missing $(SRC) — run the matching 'make release-linux-*' first"; exit 1; }
	@# spyc-jar, built beside spyc. Every release from 3.0.0 on ships it, and a
	@# spyc without one starts no tab, so its deb fails here rather than ship.
	@# A release from before it shipped has none, and apt.yml rebuilds that
	@# release's deb without it.
	@case "$(VERSION)" in 0.*|1.*|2.*) ;; *) test -f "$(dir $(SRC))$(JAR)" || { echo "missing $(dir $(SRC))$(JAR): spyc $(VERSION) ships spyc-jar beside spyc"; exit 1; } ;; esac
	@command -v dpkg-deb >/dev/null 2>&1 || { echo "dpkg-deb not found (Linux, or 'brew install dpkg')"; exit 1; }
	@rm -rf "$(DIST_DIR)/deb-$(ARCH)"
	@mkdir -p "$(DIST_DIR)/deb-$(ARCH)/DEBIAN" "$(DIST_DIR)/deb-$(ARCH)/usr/bin"
	@install -m 0755 "$(SRC)" "$(DIST_DIR)/deb-$(ARCH)/usr/bin/$(BINARY)"
	@if [ -f "$(dir $(SRC))$(JAR)" ]; then \
		install -m 0755 "$(dir $(SRC))$(JAR)" "$(DIST_DIR)/deb-$(ARCH)/usr/bin/$(JAR)"; \
	fi
	@$(call deb_copyright,$(DIST_DIR)/deb-$(ARCH),$(BINARY))
	@printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: %s\nSection: utils\nPriority: optional\nSuggests: spyc-targets\nHomepage: https://github.com/Tripstack-Corp/spyc\nDescription: Terminal workspace for coding agents, built around a shared file commander\n' \
		"$(BINARY)" "$(DEB_VERSION)" "$(ARCH)" "$(DEB_MAINTAINER)" \
		> "$(DIST_DIR)/deb-$(ARCH)/DEBIAN/control"
	dpkg-deb --build --root-owner-group "$(DIST_DIR)/deb-$(ARCH)" \
		"$(DIST_DIR)/$(BINARY)_$(DEB_VERSION)_$(ARCH).deb"
	@rm -rf "$(DIST_DIR)/deb-$(ARCH)"
	@ls -lh "$(DIST_DIR)/$(BINARY)_$(DEB_VERSION)_$(ARCH).deb"

# ---------- Install ----------------------------------------------------------

PREFIX ?= $(HOME)/.local
# Where a spyc in $(PREFIX)/bin looks for the other targets' programs.
CARRIED_DIR = $(PREFIX)/lib/spyc/targets

.PHONY: install
install: release ## Install spyc and spyc-jar to ~/.local/bin (builds release first; override with PREFIX=/usr/local)
	install -d $(PREFIX)/bin
	@# Another build's programs for remote hosts, which this spyc refuses:
	@# `make install-targets` builds and installs this one's.
	rm -rf $(CARRIED_DIR)
	install -m 755 $(TARGET_DIR)/release/$(JAR) $(PREFIX)/bin/$(JAR)
	install -m 755 $(TARGET_DIR)/release/$(BINARY) $(PREFIX)/bin/$(BINARY)
ifeq ($(shell uname),Darwin)
	codesign -s - -v $(PREFIX)/bin/$(JAR)
	codesign -s - -v $(PREFIX)/bin/$(BINARY)
endif
	@echo "✓ installed $(BINARY) and $(JAR) v$(VERSION) → $(PREFIX)/bin/"
	@case ":$$PATH:" in \
		*":$(PREFIX)/bin:"*) ;; \
		*) echo "  note: $(PREFIX)/bin is not on your PATH — add it to your shell rc:"; \
		   echo "        export PATH=\"$(PREFIX)/bin:\$$PATH\"" ;; \
	esac

# A release archive carries the other targets' programs; a local build has them
# only from here. A Linux machine can't build the Mac's. The far programs can't
# run here, so their build is read out of the file, and the host checks it by
# running them.
INSTALL_TARGETS := $(if $(filter Darwin,$(shell uname -s)),linux-x86_64 linux-aarch64,$(if $(filter x86_64,$(shell uname -m)),linux-aarch64,linux-x86_64))

.PHONY: install-targets
install-targets: $(if $(filter linux-x86_64,$(INSTALL_TARGETS)),release-linux-x86) $(if $(filter linux-aarch64,$(INSTALL_TARGETS)),release-linux-arm) ## After `make install`: build the other Linux targets and install them for remote hosts
	@head=$$(git rev-parse HEAD); said=$$($(PREFIX)/bin/$(JAR) build-info | head -1); \
	case "$$head" in "$${said:-none}"*) ;; *) echo "$(PREFIX)/bin/$(JAR) is another build's ($$said, not $$head): run make install first"; exit 1 ;; esac
	rm -rf $(CARRIED_DIR)
	@for name in $(INSTALL_TARGETS); do \
		triple=$$(awk -F'[ ="]+' -v n="$$name" '$$1 == n { print $$2 }' scripts/release-targets.toml); \
		built="$(TARGET_DIR)/$$triple/release"; \
		python3 scripts/release_archives.py stage "$$name" --spyc "$$built/$(BINARY)" --jar "$$built/$(JAR)" \
			--commit "$$(git rev-parse HEAD)" --out "$(CARRIED_DIR)" --read-build-info || exit 1; \
		rm "$(CARRIED_DIR)/$$triple/SHA256SUMS"; \
	done

.PHONY: install-debug
install-debug: release-debug ## Install symbolicated build as $(PREFIX)/bin/spyc.debug (for profiling)
	install -d $(PREFIX)/bin
	install -m 755 $(TARGET_DIR)/release-debug/$(BINARY) $(PREFIX)/bin/$(BINARY).debug
ifeq ($(shell uname),Darwin)
	codesign -s - -v $(PREFIX)/bin/$(BINARY).debug
endif
	@echo "✓ installed $(BINARY).debug v$(VERSION) → $(PREFIX)/bin/$(BINARY).debug"
	@echo "  Use this binary when running \`sample\` / \`lldb\` / \`perf\` —"
	@echo "  Rust symbols are kept so the profiler can resolve function names."

.PHONY: uninstall
uninstall: ## Remove spyc, spyc-jar and the other targets' programs from $(PREFIX)
	rm -f $(PREFIX)/bin/$(BINARY) $(PREFIX)/bin/$(JAR)
	rm -rf $(CARRIED_DIR)

.PHONY: uninstall-debug
uninstall-debug: ## Remove spyc.debug from $(PREFIX)/bin
	rm -f $(PREFIX)/bin/$(BINARY).debug

# ---------- Git hooks --------------------------------------------------------

# Ask git where the hooks live rather than assuming `.git/hooks`: from a linked
# worktree `.git` is a FILE, so the literal path doesn't exist and the install
# fails — in the layout this project actually works in. There is one hooks dir
# per repository (the common dir), which is also what
# `git::commit_hook_is_current` compares against.
HOOKS_DIR = $(shell git rev-parse --git-common-dir 2>/dev/null)/hooks

.PHONY: install-hooks
install-hooks: ## Install pre-commit hook (runs `make check` before each commit)
	@install -m 755 scripts/git-hooks/pre-commit $(HOOKS_DIR)/pre-commit
	@echo "✓ installed $(HOOKS_DIR)/pre-commit — runs 'make check' on each commit"
	@echo "  bypass with 'git commit --no-verify' (don't make a habit)"

# ---------- Doctor (preflight checks) ----------------------------------------

.PHONY: doctor
doctor: ## Check build prerequisites
	@echo "=== spyc doctor ==="
	@echo ""
	@printf "  %-24s" "rustup:" && (rustup --version 2>/dev/null || echo "MISSING — https://rustup.rs")
	@printf "  %-24s" "rustc:" && (rustc --version 2>/dev/null || echo "MISSING — install via rustup")
	@printf "  %-24s" "cargo:" && (cargo --version 2>/dev/null || echo "MISSING — install via rustup")
	@printf "  %-24s" "zig:" && (zig version 2>/dev/null || echo "MISSING — brew install zig")
	@printf "  %-24s" "cargo-zigbuild:" && (cargo zigbuild --help >/dev/null 2>&1 && echo "ok" || echo "MISSING — cargo install cargo-zigbuild")
	@printf "  %-24s" "git-cliff:" && (git-cliff --version 2>/dev/null || echo "MISSING — brew install git-cliff (only needed for changelog/releases)")
	@echo ""
	@echo "  Installed targets:"
	@rustup target list --installed 2>/dev/null | sed 's/^/    /' || echo "    (rustup not available)"
	@echo ""
	@NEED_TARGETS="x86_64-unknown-linux-musl aarch64-unknown-linux-musl aarch64-apple-darwin"; \
	INSTALLED=$$(rustup target list --installed 2>/dev/null); \
	MISSING=""; \
	for t in $$NEED_TARGETS; do \
		echo "$$INSTALLED" | grep -q "$$t" || MISSING="$$MISSING $$t"; \
	done; \
	if [ -n "$$MISSING" ]; then \
		echo "  Missing targets:$$MISSING"; \
		echo "  Fix: rustup target add$$MISSING"; \
	else \
		echo "  All cross-compile targets installed ✓"; \
	fi
	@echo ""
	@printf "  %-24s" "sysroot:" && rustc --print sysroot 2>/dev/null
	@echo ""
	@# Check for homebrew rust conflict
	@if [ -f /opt/homebrew/Cellar/rust/*/bin/rustc ] 2>/dev/null; then \
		echo "  ⚠  Homebrew rust detected — may shadow rustup. Run: brew uninstall rust"; \
	fi

# ---------- Clean ------------------------------------------------------------

# Only this checkout's build directory, unless SPYC_TARGET_DIR or CI's
# CARGO_TARGET_DIR points outside it: then it may be shared, and `cargo clean`
# there deletes every checkout's build, not this one's.
.PHONY: clean
clean: ## Remove this checkout's build directory and dist/ (refuses on a shared one; FORCE=1 overrides)
	@case "$(abspath $(TARGET_DIR))/" in "$(CURDIR)/"*|"$(SPYC_TARGET_ROOT)/$(notdir $(CURDIR))-"*) ;; *) \
		if [ -z "$(FORCE)" ]; then \
			echo "refusing: $(TARGET_DIR) is not this checkout's own build directory, so it may be shared:"; \
			echo "  cargo clean would delete every checkout's build there, not just this one's."; \
			echo "  'make prune-target' drops only dead output; 'make clean FORCE=1' wipes it anyway."; \
			exit 1; \
		fi ;; \
	esac
	cargo clean
	rm -rf $(DIST_DIR)

# The cap, then the stamp that tells it whose directory this is and when it was
# last used. Cargo gives a workspace crate the same artifacts in every checkout
# and rebuilds by mtime, so a directory last used from another checkout (only
# possible when SPYC_TARGET_DIR points several at one) could hand this one stale
# binaries: then this checkout's sources are touched so its crates rebuild, and
# dependencies stay cached.
.PHONY: target-cap
target-cap:
ifndef CI
	@$(if $(filter-out $(SPYC_TARGET_DIR),$(ENV_CARGO_TARGET_DIR)),echo '$(ENV_TARGET_NOTE)' >&2)
	@$(CARGO_TARGETS) enforce $(CARGO_TARGETS_ARGS)
	@if [ "$$(cat '$(TARGET_STAMP)' 2>/dev/null)" != '$(CURDIR)' ]; then \
		if [ -e '$(TARGET_STAMP)' ]; then \
			echo "target-cap: $(SPYC_TARGET_DIR) was last used from another checkout; rebuilding this one's crates"; \
			find src crates/spyc-vt-sys/src build.rs crates/spyc-vt-sys/build.rs -type f -exec touch {} +; \
		fi; \
		mkdir -p '$(SPYC_TARGET_DIR)' && echo '$(CURDIR)' > '$(TARGET_STAMP)'; \
	fi; \
	touch '$(TARGET_STAMP)'
endif

.PHONY: target-dir
target-dir: ## Print this checkout's build directory (export it as CARGO_TARGET_DIR for a plain cargo)
	@echo '$(TARGET_DIR)'

.PHONY: target-usage
target-usage: ## Every checkout's build directory: size, last use, and what the cap removes next
	@$(CARGO_TARGETS) usage $(CARGO_TARGETS_ARGS)

# The cap, verbose, then dead output inside every build directory it keeps
# (stale build sets, and on macOS the debug objects no executable reads; see
# scripts/prune-cargo-target.py), then spyc's own stale sets in the shared
# directory a plain `cargo` still builds into. Third-party dependencies there
# are never touched.
PRUNE_DAYS ?= 3
PRUNE_NICE = $(if $(shell command -v taskpolicy),taskpolicy -d utility,nice -n 10)

.PHONY: prune-target
prune-target: ## Apply the build-directory cap now and drop dead output from every checkout's directory (PRUNE_DAYS=3, DRY_RUN=1 to preview)
	@echo "prune-target: $$(date '+%Y-%m-%d %H:%M:%S') from $(CURDIR)"
	@$(PRUNE_NICE) $(CARGO_TARGETS) enforce --verbose --prune-objects --prune-days $(PRUNE_DAYS) \
		$(CARGO_TARGETS_ARGS) $(if $(DRY_RUN),--dry-run)
	@$(PRUNE_NICE) python3 scripts/prune-cargo-target.py --shared --days $(PRUNE_DAYS) $(if $(DRY_RUN),--dry-run)

# The cap also runs nightly, for days nobody builds: a launchd agent runs
# `make prune-target PRUNE_DAYS=1` from the main checkout at 04:00 local.
# Installed from the main checkout only, so the agent never points at a worktree
# that is later removed. Logs to ~/Library/Logs/spyc-prune-target.log.
PRUNE_AGENT_LABEL := dev.spyc.prune-target
PRUNE_AGENT_PLIST := $(HOME)/Library/LaunchAgents/$(PRUNE_AGENT_LABEL).plist

.PHONY: prune-target-agent
prune-target-agent: ## Install the nightly prune (launchd, 04:00) from the main checkout; ACTION=remove uninstalls
ifeq ($(ACTION),remove)
	-launchctl bootout gui/$$(id -u)/$(PRUNE_AGENT_LABEL) 2>/dev/null
	rm -f '$(PRUNE_AGENT_PLIST)'
	@echo "removed $(PRUNE_AGENT_LABEL)"
else
	@test "$$(git rev-parse --absolute-git-dir)" = "$$(cd "$$(git rev-parse --git-common-dir)" && pwd -P)" \
		|| { echo "run this from the main checkout, not a worktree" >&2; exit 1; }
	@mkdir -p '$(HOME)/Library/LaunchAgents' '$(HOME)/Library/Logs'
	sed -e 's|@CHECKOUT@|$(CURDIR)|g' -e 's|@HOME@|$(HOME)|g' \
		scripts/$(PRUNE_AGENT_LABEL).plist.in > '$(PRUNE_AGENT_PLIST)'
	plutil -lint '$(PRUNE_AGENT_PLIST)'
	-launchctl bootout gui/$$(id -u)/$(PRUNE_AGENT_LABEL) 2>/dev/null
	launchctl bootstrap gui/$$(id -u) '$(PRUNE_AGENT_PLIST)'
	@launchctl print gui/$$(id -u)/$(PRUNE_AGENT_LABEL) | grep -E '^\s+(state|program|path) =' | head -3
endif

# The scripts' own tests and the vendored-archive checks (Python's unittest; no
# dependencies).
.PHONY: test-scripts
test-scripts: ## Test the Python helpers in scripts/ and the vendored archives
	python3 -m unittest discover -s scripts -p 'test_*.py'

# ---------- Help -------------------------------------------------------------

.PHONY: help
help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-24s\033[0m %s\n", $$1, $$2}'
