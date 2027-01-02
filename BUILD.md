# Building spyc from source

Most users don't need this — install a pre-built binary with Homebrew,
`apt`, or a Release tarball (see [INSTALL.md](INSTALL.md)). Build from
source if you want to hack on spyc, run the tip of `main`, or target a
platform we don't ship binaries for.

For the contributor workflow (branching, the quality gate, commit
conventions), see [CONTRIBUTING.md](CONTRIBUTING.md).

## Rust toolchain

spyc is written in Rust. Install the toolchain via rustup:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Minimum supported Rust version: **1.100**, the pinned toolchain's: both move together.

Minimum macOS: **13.0** (Ventura), Apple Silicon only — spyc no longer builds
for Intel Macs. `.cargo/config.toml` sets `MACOSX_DEPLOYMENT_TARGET` for every
build from this checkout, since the vendored libghostty-vt objects are built
for 13.0.

The repo pins an exact toolchain in `rust-toolchain.toml` (currently
**1.100.0**), so rustup auto-installs and selects it on first build —
no manual `rustup default` needed. Bump that file to move the project
to a newer release.

## Build and install

```sh
git clone https://github.com/Tripstack-Corp/spyc.git
cd spyc
make install          # builds release + copies spyc and spyc-jar to ~/.local/bin (no sudo)
```

Make sure `~/.local/bin` is on your `PATH`. Most Linux distros include
it by default; on macOS add this to `~/.zshrc` (or `~/.bash_profile`):

```sh
export PATH="$HOME/.local/bin:$PATH"
```

To install system-wide instead, override `PREFIX` and use sudo:

```sh
sudo make install PREFIX=/usr/local
```

Or build and copy manually:

```sh
cargo build --release
install -m 755 target/release/spyc target/release/spyc-jar ~/.local/bin/
```

`spyc-jar` goes in the same directory as `spyc`: each tab's program runs in
one, and spyc looks for it beside itself.

`make doctor` checks that the toolchain and cross-compile prerequisites
are present before you start.

## Running CURRENT (the development stream)

Every channel in [INSTALL.md](INSTALL.md) installs a **RELEASE** — tagged,
signed, frozen. `main` is spyc's **CURRENT** stream: every merged change
lands there behind CI. It is what the author dog-foods daily, and where a
fix reaches you first.

It is also unreleased by definition — rolling, and it may break. There are
no prebuilt binaries, so CURRENT is source-only and the clone + `make
install` above *is* the install. Update by pulling and rebuilding:

```sh
git pull && make install
```

A CURRENT build says so: the version carries a `-CURRENT` suffix naming the
minor it is heading for.

```sh
$ spyc --version
spyc <x.y.z>-CURRENT (<sha>)
```

`2.1.0-CURRENT` is *on the way to* 2.1.0, never 2.1.0 itself. That suffix is
static for the whole minor cycle, so the trailing SHA is the only thing that
tells two CURRENT builds apart — quote it in a bug report. `--verbose` prints
it alongside the toolchain and terminal spyc saw:

```sh
$ spyc --verbose
🌶️ spyc 2.1.0-CURRENT
  git:     69a5ff1
  built:   …
  rustc:   …
```

To go back to a release, install through any channel in
[INSTALL.md](INSTALL.md) — a tagged build simply has no suffix. The full
stream model (CURRENT, STABLE, RELEASE, and how releases are cut) is in
[docs/RELEASE_ENGINEERING.md](docs/RELEASE_ENGINEERING.md).

## Development build

For iterating on the code, a debug build is faster:

```sh
make            # or: cargo build     — debug build
make run        # cargo run
make check      # fmt + clippy + test (the CI gate; `make deny` is separate)
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full quality gate,
`make lint-linux` for OS-gated code, and the code conventions.

## Cross-compilation

To build for a platform other than your own — or to reproduce the
release artifacts locally — you need a cross-linker. spyc uses Zig via
`cargo-zigbuild`:

```sh
brew install zig
cargo install --locked cargo-zigbuild --version 0.24.0   # 0.23 or later (#1154)
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl
rustup target add aarch64-apple-darwin
```

Then use the Makefile targets:

```sh
make dist                    # all platforms → dist/
make release-macos           # macOS Apple Silicon (aarch64 only)
make release-linux-x86       # Linux x86_64 (static, musl)
make release-linux-arm       # Linux aarch64 (static, musl)
make dist-checksums          # SHA-256 over the dist/ artifacts
make dist-sign               # GPG-sign the checksums (set GPG_KEY=<id>)
```

Linux binaries are statically linked against musl, so they run on any
distro without a libc dependency.

### Release binary size

Each binary a release ships, `spyc` and `spyc-jar` for each platform, has a
size budget in [`scripts/binary-size-budgets`](scripts/binary-size-budgets),
in bytes. `make size-check` builds this machine's release binaries as the
release does and holds each to its budget: on a Mac the arm64 pair, on
Linux the musl pair. `release.yml` checks all six before it publishes, and CI
checks Linux x86_64 on `main` after each merge. The same check fails a
binary, spyc's or the jar's, that carries a debug knob:
`SPYC_JAR_TEST_LIFELINE`, the variable a debug build's tests tie their jars
with, or any variable spyc's and the jar's pause points and fault points read (`SPYC_PAUSE`, `SPYC_JAR_PAUSE`,
`SPYC_PANIC_AT` and the rest, listed in the script), or the hidden argument
`--spyc-debug-knob` that hands a debug spyc its knobs once it has taken them
out of its environment (`spyc_jar::knobs`). A release build must hold no
trace of a test's variable, a pause point or a fault point.
`make check-ci` can't build a release binary, so it runs the check's own
tests, one of which reads the source: each `SPYC_` name in code under
`#[cfg(debug_assertions)]` must be on the script's list and in
`spyc_jar::knobs::NAMES`, and no name on the list, the hidden argument
included, may be in code a release build compiles. Both halves catch a
knob's name written out: one string in the source, one run of bytes in the
binary. A name put together at run time, with `format!` or by joining
pieces, is in neither, so neither half sees it: that is for code review,
and the compiler's gate, every knob read only under
`#[cfg(debug_assertions)]`, is what keeps it out of a release build.

A budget is a ratchet, like the file-size guards. When a binary outgrows its
budget, raise that one in a commit of its own that says what grew and why: a
new dependency, a feature, a toolchain change. Set it about 10% over the new
size, so the next notable growth is noticed too.

### Programs for remote hosts

A release archive also carries `spyc` and `spyc-jar` for the other two platforms,
under `lib/spyc/targets`, for a [remote host](docs/features/pane.md#remote-hosts) of
theirs. `make install` installs none, and takes away what another build left there. To
open a tab on a Linux host from a local build, install its programs too:

```sh
make install && make install-targets
```

That needs the cross-linker above. It builds both Linux targets on a Mac, and the
other Linux one on Linux, which can't build the Mac's.

`scripts/release_archives.py` packs the archives, from programs that are built
already. Nothing sets a budget for an archive's size: it holds the six programs, each
within its own, and the packing prints each archive's.

### Licence notices

`make licences` writes `dist/THIRD-PARTY-LICENSES`: every crate and library built into
`spyc` and `spyc-jar`, for the three platforms together, with its licence and the
licence's text. Each release archive carries it, and each `.deb` has it in
`/usr/share/doc/<package>/copyright`, after spyc's own `LICENSE`. It uses no network, so
run `cargo fetch --locked` first if cargo hasn't downloaded every crate, those of the
other platforms included. The same `Cargo.lock` and Rust toolchain give the same file. It
names that `Cargo.lock` by its SHA-256, and packing a release or a `.deb` refuses a file
made from another one.

`spyc --licenses` prints the same file. A release is built with it inside: `make licences`
writes `dist/THIRD-PARTY-LICENSES.gz` too, and `build.rs` embeds the file that
`SPYC_LICENCES` names. Any other build holds none, and the flag says where to find it. To
build one that does:

```sh
make licences
SPYC_LICENCES=$PWD/dist/THIRD-PARTY-LICENSES.gz make release
```

CI makes it on each pull request, and it fails, with the crate's name, when a new
dependency:

- ships no licence text: put the text in `scripts/licences` and name the crate, the file
  and the reason in `NO_TEXT` in `scripts/licence_notices.py`;
- holds C code or a compiled library: say whose it is in `NATIVE` there;
- has no licence that `.config/deny.toml` allows.

It fails too when Ghostty's pin moves, until someone reads the libraries and versions in
the new pin's `build.zig.zon` and those under its `pkg/` and changes `LIBRARIES_READ_FOR`, and
when syntect's themes
aren't those of `THEMES`.

libghostty-vt's archives hold more than Ghostty: Highway, simdutf, Wuffs, Zig's
`compiler_rt`, uucode, Unicode's character tables and Bjoern Hoehrmann's UTF-8 tables.
`ARCHIVED` and `IN_GHOSTTY` there say whose each part is. The texts of the last two are
uucode's own copies, in `scripts/licences/unicode.txt` and `hoehrmann.txt`.

musl's `COPYRIGHT` leaves some notices in its source files. They are in
`scripts/licences/musl-sources.txt`, each text once, with its holders and the files each of them
is named in. It says which copy of musl they were read in. A new
Zig may bring another musl: when `release.yml` names one of another minor version, a
script test fails until they are read again. musl is listed for the Mac too, as Zig's
`compiler_rt`, in every libghostty-vt archive, has mathematics ported from it, and so is
LLVM, for functions ported from its compiler-rt.

## Debian package

`make deb` wraps a built Linux binary into a `.deb` (requires
`dpkg-deb`, so run it on Linux or `brew install dpkg` on macOS). Build
the target binary first, then package it:

```sh
make release-linux-x86 && make deb-x86    # → dist/spyc_<version>_amd64.deb
make release-linux-arm && make deb-arm    # → dist/spyc_<version>_arm64.deb
make deb                                  # both (binaries must already exist)
```

A package needs the licence notices too: `make licences` first. An old file in `dist/`, made
from another `Cargo.lock`, is refused.

These are the same packages the release pipeline publishes to the
`apt` repository — see
[docs/RELEASE_ENGINEERING.md](docs/RELEASE_ENGINEERING.md) for how the
hosted apt repo is built and signed.

## Build output and disk

**Build output is disk-expensive: one gate run leaves ~4 GB, and worktree-per-PR multiplies it** — thirteen parked worktrees once reached **57 GB**, and a shared cache **150 GB**. So `make` builds each checkout into **a directory of its own under `~/.cache/spyc/target`**, named for the checkout and a hash of its path, and caps them all.

- **Why per checkout.** A workspace crate's test binary lands at the same path whichever checkout builds it, so with one shared directory two worktrees' gates could run each other's binaries, and their builds serialized on one cargo lock. A directory per checkout ends both. The price is that each checkout compiles its own dependencies: the first build in a new worktree takes a few minutes.
- **How.** The Makefile exports `CARGO_TARGET_DIR`, overriding the environment and `[build] target-dir` in `~/.cargo/config.toml`, which other projects rely on and is left alone. `make target-dir` prints this checkout's directory; for a plain `cargo`, `export CARGO_TARGET_DIR=$(make -s target-dir)` first, or it builds into the shared directory. Recipes use `$(TARGET_DIR)`, never `target/`. CI keeps cargo's own `target/`, which its cache restores (`CI` is set there).
- **The cap**, applied before every cargo target by `scripts/cargo_targets.py`: a directory whose worktree is gone goes at once, one unused for `SPYC_TARGET_IDLE_DAYS` (2) goes, then the least recently used while they total more than `SPYC_TARGET_CAP_GIB` (40) or the disk has less than `SPYC_TARGET_MIN_FREE_GIB` (20) free. It never removes this checkout's, one a cargo process holds, or one used in the last `SPYC_TARGET_GRACE_MIN` (60) minutes. `make target-usage` shows each directory's size, last use and what goes next.
- **Inside each directory**, macOS leaks: every incremental rebuild leaves the previous build's per-codegen-unit debug objects beside the executable (one test binary had 131k of them while its debug map read 256): in a profile's `deps/` before Rust 1.100, and in each unit's `build/<package>/<hash>/out/` since. `make prune-target` applies the cap, then `scripts/prune-cargo-target.py` to every directory it keeps, deleting build sets untouched for `PRUNE_DAYS` and objects no executable's debug map references, and then spyc's own stale sets in the shared directory a plain `cargo` uses, never a third-party dependency there. `cargo sweep` can't do the objects, since it judges whole sets.
- **Nightly.** `make prune-target-agent`, from the main checkout, installs a launchd job running `make prune-target PRUNE_DAYS=1` at 04:00, for days nobody builds; it logs to `~/Library/Logs/spyc-prune-target.log` with a dated line per run.
- **`make clean`** deletes this checkout's directory only, and refuses when `SPYC_TARGET_DIR` points it somewhere shared (`FORCE=1` overrides). **`fuzz/` is a separate workspace**: through `make fuzz` it builds into this checkout's directory; a plain `cargo fuzz` writes `fuzz/target`, another ~2.6 GB.

`remove_worktree` as soon as a PR merges: the cap drops that worktree's directory on the next build anywhere.

## Crate shape

spyc is a **lib + bin** crate: `src/lib.rs` owns every module and the
`run()` entry point; `src/main.rs` is a thin shim. The split lets
`fuzz/` (a standalone nightly workspace) link the library. New fuzz
entry points go through the `pub mod fuzz` facade in `lib.rs` rather
than widening module visibility.
