#!/usr/bin/env bash
# Hold each shipped binary, spyc's and the jar's alike, to its size budget
# (#933), and to carrying no debug knob (#1793): SPYC_JAR_TEST_LIFELINE, and
# each variable spyc's and the jar's pause points and fault points read, are
# read and set by debug builds only, as is the hidden argument
# --spyc-debug-knob that hands a debug spyc its knobs. One list serves both
# binaries. scripts/test_binary_size.py holds it to every name in debug-only
# code.
#
# What the check catches is a knob's name written out. A pause or fault point
# compiled into a release build carries its knob's name as one run of bytes,
# which this script finds in the binary; scripts/test_binary_size.py finds the
# same name as one string in source a release build compiles, before any
# release build. A name put together at run time (format!, concat, a join of
# pieces) is in neither, so neither half sees it: that is for code review, and
# the compiler's gate, every knob read only under #[cfg(debug_assertions)], is
# the defence.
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
debug_only="SPYC_JAR_TEST_LIFELINE
SPYC_PAUSE SPYC_PAUSE_DIR SPYC_PANIC_AT SPYC_HANDOVER_FAULT
SPYC_JAR_PAUSE SPYC_JAR_PAUSE_DIR SPYC_JAR_PANIC_AT SPYC_JAR_PANIC
SPYC_JAR_TIMEOUT_FAULT SPYC_JAR_RESUME_FAULT SPYC_JAR_THREAD_FAULT SPYC_JAR_HOLDER_FAULT
SPYC_JAR_EXEC_FAULT
SPYC_JAR_STRETCH SPYC_JAR_ASK_HOLDS_MS SPYC_JAR_END_GAP SPYC_JAR_HOLD_WRITERS SPYC_JAR_SOCKET_CHECK_MS
SPYC_JAR_SOCKET_FIRST_CHECK_MS SPYC_JAR_START_NOTICE_MS SPYC_ATTACH_HOLD_INPUT
SPYC_JAR_REAP_FAULT SPYC_JAR_LOCK_FAULT SPYC_RELEASE_ANSWER_WAIT_MS SPYC_RELEASE_LOOP_WAIT_MS
SPYC_DRAWN_NAMES SPYC_END_UNTIMED SPYC_ASKS_NO_PROCESS
--spyc-debug-knob"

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
        if LC_ALL=C grep -q -a -F -e "$var" "$path"; then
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
    echo "over a budget, unchecked, or carrying a debug knob: see BUILD.md, \"Release binary size\""
    exit 1
fi
