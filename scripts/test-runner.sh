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
# Anything else, as `cargo run`'s spyc, is started as if this weren't here. A
# test binary's name ends in cargo's hash.
hex='[0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
case ${1##*/} in
  *-$hex$hex$hex$hex) ;;
  *) exec "$@" ;;
esac

SPYC_TEST_NO_AGENTS=$(cd "$(dirname "$0")/.." && pwd)/tests/no-agents || exit 1
SPYC_TEST_AGENT_RECORD=$(mktemp "${TMPDIR:-/tmp}/spyc-test-agents.XXXXXX") || exit 1
PATH=$SPYC_TEST_NO_AGENTS/bin:${PATH:-/usr/bin:/bin}
ZDOTDIR=$SPYC_TEST_NO_AGENTS/zsh
export SPYC_TEST_NO_AGENTS SPYC_TEST_AGENT_RECORD PATH ZDOTDIR
unset SPYC_TEST_NAME

# A Ctrl-C ends the test binary, and then this, its record removed.
trap : INT
"$@"
status=$?
if [ -s "$SPYC_TEST_AGENT_RECORD" ]; then
  echo "FAILED: a test started an agent that is no stand-in of its own (src/no_agents.rs):" >&2
  cat "$SPYC_TEST_AGENT_RECORD" >&2
  [ "$status" -ne 0 ] || status=101
fi
rm -f "$SPYC_TEST_AGENT_RECORD"
exit "$status"
