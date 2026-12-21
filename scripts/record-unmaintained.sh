#!/usr/bin/env bash
# Record every unmaintained-crate advisory in the dependency graph: print a
# table of crate, version and advisory id, and append it to the GitHub job
# summary when `GITHUB_STEP_SUMMARY` is set. Never fails on what it finds.
#
# `make deny` (the gate) reports an unmaintained crate as a warning, so it can't
# hold a release; this is where the notice is kept. It re-reads the advisories
# check as JSON with the gate's own flags and the advisory database the gate
# already fetched (`--disable-fetch`).
#
# usage: record-unmaintained.sh [cargo-deny global option...]
#   e.g. record-unmaintained.sh --manifest-path other/Cargo.toml
# Exit status: 0 once the report is read, whatever it lists; 1 when cargo-deny
# produced no report (missing tool or database): in `audit.yml`, whose step
# has `continue-on-error`, that is an error annotation on a passed step, and
# the job summary says "not recorded".
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
summary="${GITHUB_STEP_SUMMARY:-/dev/null}"
report="$(mktemp)"
trap 'rm -f "$report"' EXIT

# cargo-deny writes its JSON lines to stderr, alongside cargo's own messages;
# its exit status is the gate's business, not this script's.
cargo deny --format json "$@" --all-features check --disable-fetch \
  --config "$root/.config/deny.toml" --warn unmaintained advisories \
  2>"$report" >/dev/null || true

# Fail closed: no summary line means the check never ran, not "none found".
# `jq -e` exits non-zero when nothing matches; no pipe, so no SIGPIPE race.
if ! jq -eR 'fromjson? | select(.type == "summary")' "$report" >/dev/null; then
  echo "cargo-deny produced no advisories report; unmaintained crates not recorded:" >&2
  cat "$report" >&2
  echo "Unmaintained crates: **not recorded** (cargo-deny produced no advisories report)." >>"$summary"
  exit 1
fi

rows="$(jq -rR 'fromjson? | select(.type == "diagnostic" and .fields.code == "unmaintained")
  | .fields.graphs[0].Krate as $k | .fields.advisory.id as $id
  | "| `\($k.name)` | \($k.version) | [\($id)](https://rustsec.org/advisories/\($id)) |"' "$report" | sort -u)"

{
  echo "### Unmaintained crates (recorded; not a failure)"
  echo
  if [ -z "$rows" ]; then
    echo "None."
  else
    echo "| Crate | Version | Advisory |"
    echo "|---|---|---|"
    echo "$rows"
  fi
} | tee -a "$summary"
