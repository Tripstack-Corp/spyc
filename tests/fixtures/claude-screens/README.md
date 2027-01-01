# Screens of Claude Code

What Claude Code 2.1.352 drew, as text. `asks-*` shows a question, a dialog or a view
in the place of its input box. `box-*` shows the box, which text typed then goes into.

The program is the real one. The model was the stand-in of
[`scripts/record-claude-fixtures`](../../../scripts/record-claude-fixtures), in a home of its
own, so no account, person or machine is in them. The header is cut, and so is the folder's
path, which reads `/demo`. They are from panes of 120, 60 and 24 columns (`-narrow`).

| Fixture | What it shows |
|---|---|
| `box-draft-*` | In `/tui fullscreen` a long draft scrolls in its box, whose rules then say how many rows are above and below. The first row shown has no `❯`. |
| `box-slash-menu*` | In `/tui default` the `/` menu stands under the box, a `❯` on one row. |
| `box-helpers*` | `↓` went to the list of subagents under the box. A paste still goes into the box. |
| `asks-plan-clipped` | In `/tui default` the top of a long plan is above the screen. What is left starts like a clipped draft: indented rows over a rule. |

`src/app/harness_tests/send_at_a_question.rs` reads every file here.
