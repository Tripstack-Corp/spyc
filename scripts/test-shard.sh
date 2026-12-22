#!/usr/bin/env bash
# Runs one part of `make test`, so CI's Linux job can run the parts side by side:
#
#   scripts/test-shard.sh guards     the library tests that read the source (the slowest)
#   scripts/test-shard.sh lib        every other library test
#   scripts/test-shard.sh programs   the binaries', the examples' and tests/*.rs
#   scripts/test-shard.sh --check    fail unless the parts hold each test of `make test` once
#
# `--check` is what lets a part be added or moved: a test in no part, or in two, fails it.
set -euo pipefail
cd "$(dirname "$0")/.."

# A library test whose name holds one of these is a `guards` test.
guards=(guard handover_fault::tests)
skips=()
for g in "${guards[@]}"; do skips+=(--skip "$g"); done

# part NAME [ARG...]: that part's tests, with ARG for the test binaries.
part() {
  local name=$1
  shift
  case $name in
    guards) cargo test --locked --workspace --lib -- "${guards[@]}" "$@" ;;
    lib) cargo test --locked --workspace --lib -- "${skips[@]}" "$@" ;;
    programs) cargo test --locked --workspace --bins --examples --test '*' -- "$@" ;;
    *)
      echo "usage: scripts/test-shard.sh guards|lib|programs|--check" >&2
      return 2
      ;;
  esac
}

# The names `cargo test` lists, sorted, a name in two binaries kept twice.
names() { grep -E ': (test|bench)$' | sort; }

if [ "${1:-}" = --check ]; then
  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  cargo test --locked --workspace --all-targets -- --list | names > "$dir/all"
  for p in guards lib programs; do part "$p" --list; done | names > "$dir/parts"
  [ -s "$dir/all" ] || { echo "no tests listed" >&2; exit 1; }
  diff -u "$dir/all" "$dir/parts" || { echo "the parts don't hold each test once (- in none, + in two)" >&2; exit 1; }
  echo "$(wc -l < "$dir/all" | tr -d ' ') tests, each in one part"
  exit 0
fi

# The whole build first, as `make test` makes it: a library test drives the
# spyc and spyc-jar binaries, which `--lib` alone doesn't build.
cargo test --locked --workspace --all-targets --no-run
part "${1:-}"
