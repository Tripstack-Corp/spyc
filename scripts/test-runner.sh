#!/bin/sh
# How cargo starts what it built (`runner` in `.cargo/config.toml`):
#
#   scripts/test-runner.sh PROGRAM [ARG...]
#
# A test binary finds no real agent: `claude`, `codex`, `agy` and `zot` are first
# on PATH as tests/no-agents/bin's, which start nothing, and zsh reads its
# start-up files in tests/no-agents/zsh. If one was started all the same the run
# fails, and says which test's it was. src/no_agents.rs has the rest, and starts
# nothing in a test binary run without this.
#
# And a test leaves no program running: the library's tests note each one they
# start in a tab (src/test_noted.rs), and one that still runs once the test
# binary has ended, or a member of its group, fails the run with its test's name.
# It is looked for by the pids and starts noted alone, and nothing is signalled.
#
# Anything else, as `cargo run`'s spyc, is started as if this weren't here. A
# test binary's name ends in cargo's hash.
hex='[0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
case ${1##*/} in
  *-$hex$hex$hex$hex) ;;
  *) exec "$@" ;;
esac

SPYC_TEST_NO_AGENTS=$(cd "$(dirname "$0")/.." && pwd)/tests/no-agents || exit 1
SPYC_TEST_AGENT_RECORD=$(mktemp "${TMPDIR:-/tmp}/spyc-test-agents.XXXXXX") || exit 1
SPYC_TEST_NOTED=$(mktemp "${TMPDIR:-/tmp}/spyc-test-noted.XXXXXX") || exit 1
PATH=$SPYC_TEST_NO_AGENTS/bin:${PATH:-/usr/bin:/bin}
ZDOTDIR=$SPYC_TEST_NO_AGENTS/zsh
export SPYC_TEST_NO_AGENTS SPYC_TEST_AGENT_RECORD SPYC_TEST_NOTED PATH ZDOTDIR
unset SPYC_TEST_NAME

# The programs noted that still run, a line each: the test, the pid, its state and
# its command line. A pid is its program's only with the start noted (`ps` says
# the time since, so to a second or two). A group is its leader's; once the leader
# has gone, its number may come round again, so what is left in the group is the
# test's only if one of it started before the leader was seen gone.
left() {
  pids=$(cut -d ' ' -f 1 "$SPYC_TEST_NOTED" | sort -un | paste -s -d , -)
  [ -n "$pids" ] || return 0
  members=$(pgrep -g "$pids" | paste -s -d , -)
  ps -o pid=,pgid=,etime=,stat=,args= -p "$pids${members:+,$members}" |
    awk -v ended="$ended" -v now="$(date +%s)" -v noted="$SPYC_TEST_NOTED" '
      BEGIN {
        while ((getline line < noted) > 0) {
          split(line, f, " ")
          if (f[2] == "gone") gone[f[1]] = f[3]
          else { noted_at[f[1]] = f[2]; test[f[1]] = f[3]; gone[f[1]] = ended }
        }
      }
      {
        n = split($3, t, /[-:]/)
        age = t[n] + 60 * t[n - 1] + (n > 2 ? 3600 * t[n - 2] : 0) + (n > 3 ? 86400 * t[n - 3] : 0)
        start = now - age
        pid = $1; group[pid] = $2; state[pid] = $4
        $1 = $2 = $3 = $4 = ""; sub(/^ +/, ""); args[pid] = $0
        since = start - noted_at[pid]
        if ((pid in test) && since >= -2 && since <= 2) ours[pid] = 1
        of = group[pid]
        if ((of in test) && start >= noted_at[of] - 2 && start <= gone[of] + 1) left_of[of] = 1
      }
      END {
        for (pid in group) {
          if (state[pid] ~ /^Z/) continue
          by = (pid in ours) ? pid : group[pid]
          if ((by in group) ? (by in ours) : (by in left_of)) print test[by] ": " pid, state[pid], args[pid]
        }
      }'
}

# A Ctrl-C ends the test binary, and then this, its record removed.
trap : INT
"$@"
status=$?
ended=$(date +%s)
if [ -s "$SPYC_TEST_AGENT_RECORD" ]; then
  echo "FAILED: a test started an agent that is no stand-in of its own (src/no_agents.rs):" >&2
  cat "$SPYC_TEST_AGENT_RECORD" >&2
  [ "$status" -ne 0 ] || status=101
fi
# A jar ends its program a moment after its test process has gone. The clock
# bounds the wait for that.
looks=0
while still=$(left) && [ -n "$still" ] && [ "$looks" -lt 50 ]; do
  looks=$((looks + 1))
  sleep 0.2
done
if [ -n "$still" ]; then
  echo "FAILED: a test left a program of its own running (src/test_noted.rs); end each by its pid:" >&2
  echo "$still" >&2
  [ "$status" -ne 0 ] || status=101
fi
rm -f "$SPYC_TEST_AGENT_RECORD" "$SPYC_TEST_NOTED"
exit "$status"
