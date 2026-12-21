# Architecture: Build

Part of [ARCHITECTURE.md](../../ARCHITECTURE.md): the build and its vendored archive.

## The vendored archive defines no C library function

<!-- SPYC-TRAP: vendored-libc-symbols -->
None of spyc's `memset`, `memcpy`, `memmove`, `memcmp` and `strlen` comes from
the vendored libghostty-vt archive, on any shipped target. A global that a
loaded archive member defines takes part in the final link, and Apple's `ld`
binds an undefined symbol to it before libSystem, weak or not; a static musl
link takes it over musl's. So any C library function left global in the archive
replaces the platform's for all of spyc. Where each one comes from instead, in
the release builds of `cd413b07`:

| target | `memset` | `memcpy` | `memmove` | `memcmp` | `strlen` | checked by |
|---|---|---|---|---|---|---|
| macOS, arm64 and x86_64 | libSystem | libSystem | libSystem | libSystem | libSystem | `nm -m`: each is `(undefined) external ... (from libSystem)` |
| `x86_64-unknown-linux-musl` | musl | `compiler_rt` | `compiler_rt` | musl | musl | each function's bytes in spyc compared with the objects the linker had |
| `aarch64-unknown-linux-musl` | musl | `compiler_rt` | `compiler_rt` | musl | musl | the same |
| `x86_64-unknown-linux-gnu` | glibc | glibc | glibc | glibc | glibc | `nm -D`: each is an import, `memset@GLIBC_2.2.5` |

No release ships `x86_64-unknown-linux-gnu`; it is what `cargo install` builds
on glibc Linux, and what CI tests. That binary also defines `ceilf`, `floorf`,
`fma`, `fmaf`, `fmodf` and `roundf` as weak globals. They are Rust's own
`compiler_builtins`, the same size as the copies in the toolchain's rlib, not the
archive's.

On the musl targets, "musl" and "`compiler_rt`" are Zig's: `release.yml` links
them with `cargo zigbuild` and Zig 0.14.0, which adds its own musl `libc.a`
and `compiler_rt`. That `libc.a` has no `memcpy` or `memmove` (`llvm-ar x` reports
`'memcpy.o' was not found`), so those two come from `compiler_rt`.
On `aarch64-unknown-linux-musl`, ghostty's own `memset` is also in the binary,
as a local symbol only ghostty's code calls. #1148 has the byte comparison.

**Changing the Zig version in `release.yml` changes which routines the musl
binaries use, so benchmark before bumping it.** Zig 0.17.1's
`lib/zig/c/string.zig` takes all five from `compiler_rt` for musl (lines 9 to
13 and 31):

```zig
        // memcpy implemented in compiler_rt
        // memmove implemented in compiler_rt
        // memset implemented in compiler_rt
        // memcmp implemented in compiler_rt
        // strlen is in compiler_rt
```

The archive has had two sources of them, and keeping both out depends on the
ghostty pin and on the vendoring recipe:

- **Zig's `compiler_rt.o`**, which defines the string, maths and
  stack-protector functions. ghostty's own `libsystem_override.sh` localizes
  them, but only when the build host is Darwin, and spyc builds its archives on
  Linux. ghostty does not support cross-compiling to Darwin: "We don't support
  cross-compiling to Darwin" (`src/build/SharedDeps.zig`, line 182, at ghostty
  `f08437b7956abdefa0d6e0431c495303a7009069`). `scripts/unexport-libc.py` makes
  the ones in `vendor/LIBC_SYMBOLS` local with LLVM 20's `llvm-objcopy` during
  vendoring instead.
- **ghostty's own `memset`** (`quirks_memset.zig`), exported weak beside
  compiler_rt's. Zig 0.16 and later write a weak `@export` to Mach-O as an
  ordinary symbol (an LLVM alias the Mach-O writer emits without its weak flag,
  llvm/llvm-project#229283), so up to libghostty-vt 1.0.0 the archive defined
  `memset` twice, `ld` warned of a duplicate, and spyc ran compiler_rt's
  byte-at-a-time copy. ghostty stopped exporting it on Darwin in `9899c07`,
  first in `vt-1.0.1`; it still does on `aarch64-unknown-linux-musl`, where the
  recipe localizes it like compiler_rt's (`unexport-libc.py --listed-only`).

A pin before `9899c07`, a ghostty that exports another C library function, or
a recipe that skips the localization brings one back.
`scripts/check-libsystem-binding.sh` checks a macOS binary against
`vendor/LIBC_SYMBOLS`: `tests/libsystem_binding.rs` runs it on the test build,
and the release workflow on the macOS tarball before
upload. `scripts/check-linux-libc-binding.sh` checks a glibc Linux binary the
same way, allowing only `compiler_builtins`' own copies, and
`tests/libc_binding.rs` runs it on CI's test build. Neither check can apply to a
static musl binary, which defines every C library function itself. `scripts/test_vendored_archives.py` checks the committed archives, and
the vendored-archives job the ones it rebuilds. The evidence, with the commands that reproduce it, is in
[`spikes/zig-macho-weak-export/`](../../spikes/zig-macho-weak-export/README.md).
