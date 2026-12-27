# Recorded Claude Code sessions

`claude@<version>/<situation>/` holds what that version of Claude Code wrote and
gave its hooks, cleaned (#1812):

- `session.jsonl`: the session file. `fork` also has `parent.jsonl`, the
  session it was forked from.
- `hooks.jsonl`: the payload of each hook spyc installs, one a line, in order.
- `subagents/`: the subagent's records and metadata.

`src/app/harness_tests/claude_fixtures.rs` runs every version through spyc's
readers and says what the strip, the dot and the transcript view show.
`src/claude_fixture_guard.rs` looks for anything of a real person or machine.

## To record a new version

    scripts/record-claude-fixtures

It takes the `claude` on your `PATH`, needs Python and no login, and is done in
under a minute. It runs ten short sessions in a folder of their own, with an
environment made there, so nothing of your own settings or account is in them.

**It stops at a field it doesn't know and names it.** Look at what the field
holds, add its path to `RECORDS`, `META` or `HOOK` with what is to be done with
it, and clean the same recording again rather than make another:

    scripts/record-claude-fixtures --keep /tmp/raw
    scripts/record-claude-fixtures --clean /tmp/raw

What `--keep` kept isn't clean: delete it, never commit it. Then run the two
tests above, and **read every line of the new files** before you commit them.
Keep a version only while it shows a shape the newest doesn't: all of them
together may take 300 KB.

## What they don't show

- **The model is a stand-in.** Claude Code is real, the server it talks to is in
  the script, with set replies. So a field Claude Code copies from the API
  (`message.usage`, a message's id, a stop reason) has the shape the script
  sends. A change Anthropic makes there isn't seen: change the stand-in when
  the API does.
- A usage limit and an authentication failure weren't recorded.
- `Notification` waits a few seconds for an answer, so an approval given at once
  has none. No idle one was recorded.
- A subagent runs in the background in this version, so that is the only kind.
- Attachments, API requests, prompts of Anthropic's and tool descriptions are cut
  to `<cut>`, whatever their type was. Durations and costs are 0. Times are a
  second apart in the order of the real ones.
