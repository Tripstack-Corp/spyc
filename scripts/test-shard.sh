#!/usr/bin/env bash
# Runs one part of `make test`, so CI's Linux job can run the parts side by side:
#
#   scripts/test-shard.sh docs       the library tests that read the repo's documentation,
#                                    all that a pull request changing only docs runs
#   scripts/test-shard.sh guards     the library tests that read the source (the slowest)
#   scripts/test-shard.sh lib        every other library test
#   scripts/test-shard.sh programs   the binaries', the examples' and tests/*.rs
#   scripts/test-shard.sh --check    fail unless the parts hold each test of `make test` once
#
# `--check` is what lets a part be added or moved: a test in no part, or in two, fails it.
# And a test outside `docs` that opens a doc fails its part, on Linux (docs_only.py --watch).
set -euo pipefail
cd "$(dirname "$0")/.."
parts=(docs guards lib programs)

# A library test whose name holds one of these is a `docs` test, and none of them
# starts the spyc or spyc-jar binary: that part doesn't build them.
docs=(
  app::command_table::tests::every_command_is_documented_for_users
  app::mod_tests::guard_tests::a_per_file_documented_subdir_is_documented_completely
  app::mod_tests::guard_tests::every_app_module_is_in_the_agents_index
  app::mod_tests::guard_tests::traps_
  changelog_guards::
  comment_label_guard::
  config::dsl::tests::every_shipped_keymap_example_parses
  config::dsl::tests::the_action_name_table_lists_every_action
  keymap::resolver::tests::documented::
  link_guard::
  pane::jar::guard_tests::the_protocol
  pane::jar::record_tests::checks::the_protocol_documents_a_records_format
  size_guard::agents_md_stays_slim
  size_guard::hub_pages_stay_overviews
  style_guard::
)
# A library test whose name holds one of these, and none of those, is a `guards` test.
guards=(guard handover_fault::tests)
not_docs=()
for d in "${docs[@]}"; do not_docs+=(--skip "$d"); done
not_guards=()
for g in "${guards[@]}"; do not_guards+=(--skip "$g"); done

cargo=(cargo)

# part NAME [ARG...]: that part's tests, with ARG for the test binaries.
part() {
  local name=$1
  shift
  case $name in
    docs) "${cargo[@]}" test --locked --workspace --lib -- "${docs[@]}" "$@" ;;
    guards) "${cargo[@]}" test --locked --workspace --lib -- "${guards[@]}" "${not_docs[@]}" "$@" ;;
    lib) "${cargo[@]}" test --locked --workspace --lib -- "${not_guards[@]}" "${not_docs[@]}" "$@" ;;
    programs) "${cargo[@]}" test --locked --workspace --bins --examples --test '*' -- "$@" ;;
    *)
      echo "usage: scripts/test-shard.sh docs|guards|lib|programs|--check" >&2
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
  for p in "${parts[@]}"; do part "$p" --list; done | names > "$dir/parts"
  [ -s "$dir/all" ] || { echo "no tests listed" >&2; exit 1; }
  diff -u "$dir/all" "$dir/parts" || { echo "the parts don't hold each test once (- in none, + in two)" >&2; exit 1; }
  # A pattern of `docs` that names no test is a test renamed, now in another part.
  part docs --list | names > "$dir/docs"
  for d in "${docs[@]}"; do
    grep -qF -- "$d" "$dir/docs" || { echo "no test is named $d" >&2; exit 1; }
  done
  echo "$(wc -l < "$dir/all" | tr -d ' ') tests, each in one part"
  exit 0
fi

if [ "${1:-}" != docs ]; then
  # The whole build first, as `make test` makes it: a library test drives the
  # spyc and spyc-jar binaries, which `--lib` alone doesn't build.
  cargo test --locked --workspace --all-targets --no-run
  cargo=(python3 scripts/docs_only.py --watch cargo)
fi
part "${1:-}"
