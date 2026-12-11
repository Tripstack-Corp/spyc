#!/usr/bin/env bash
# Hold each shipped binary to its size budget (#933), and to carrying no test's
# variable: SPYC_JAR_TEST_LIFELINE, and the directories of spyc's and the jar's
# pause points (SPYC_PAUSE_DIR, SPYC_JAR_PAUSE_DIR, #1793), are read and set by
# debug builds only. A pause point compiled into a release build reads one.
#
#   scripts/binary-size.sh NAME=PATH...
#
# NAME is a line in the budgets file (scripts/binary-size-budgets, or
# $SPYC_SIZE_BUDGETS), PATH the binary. Prints each one's size, its budget and
# the room left, and fails when one is over its budget, has none, isn't
# there, or carries one of the variables. On CI the same table goes to the job's
# summary.
set -euo pipefail

budgets="${SPYC_SIZE_BUDGETS:-$(dirname "$0")/binary-size-budgets}"
[ -f "$budgets" ] || { echo "no budgets file at $budgets"; exit 1; }
[ "$#" -gt 0 ] || { echo "usage: $0 NAME=PATH..."; exit 2; }

# Each name only a debug build holds.
debug_only="SPYC_JAR_TEST_LIFELINE SPYC_PAUSE_DIR SPYC_JAR_PAUSE_DIR"

mib() { awk -v b="$1" 'BEGIN { printf "%.2f MiB", b / 1048576 }'; }

failed=0
table="| Binary | Size | Budget | Room |
|---|---:|---:|---:|"
for pair in "$@"; do
    name="${pair%%=*}"
    path="${pair#*=}"
    budget=$(awk -v n="$name" '$1 == n { print $2 }' "$budgets")
    if [ -z "$budget" ]; then
        echo "$name: no budget in $budgets"
        failed=1
        continue
    fi
    if [ ! -f "$path" ]; then
        echo "$name: no binary at $path"
        failed=1
        continue
    fi
    size=$(wc -c < "$path" | tr -d ' ')
    room=$((budget - size))
    if [ "$room" -lt 0 ]; then
        verdict="OVER by $(mib $((-room)))"
        failed=1
    else
        verdict="$(mib "$room") left"
    fi
    for var in $debug_only; do
        if LC_ALL=C grep -q -a -F "$var" "$path"; then
            echo "$name: carries $var, which only a debug build may"
            verdict="$verdict; carries $var"
            failed=1
        fi
    done
    printf '%-26s %10s of %10s  %s\n' "$name" "$(mib "$size")" "$(mib "$budget")" "$verdict"
    table="$table
| \`$name\` | $(mib "$size") | $(mib "$budget") | $verdict |"
done

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    printf '### Release binary sizes\n\n%s\n' "$table" >> "$GITHUB_STEP_SUMMARY"
fi
if [ "$failed" != 0 ]; then
    echo "over a budget, unchecked, or carrying a test's variable: see BUILD.md, \"Release binary size\""
    exit 1
fi
