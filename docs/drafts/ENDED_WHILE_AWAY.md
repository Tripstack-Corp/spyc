# A command that ended with no spyc there

A design for [#2788](https://github.com/Tripstack-Corp/spyc/issues/2788). Part C is built on a branch, with the owner's yes to questions 1 and 2. Part B and question 3 aren't built. What follows describes spyc before it. The rule: spyc never starts a program twice, and never drops its last record of a program that may still run. Red tests: `tests/jar_adopt/ended_away.rs`. "Read" marks what no run has shown.

**In short.** The 60 seconds aren't the fault. `spyc -r` starts a command whenever its program has ended, whoever ended it. It should start again only what a quit ended. That needs no new file, jar byte or saved field. A longer wait in the jar then keeps the exit code and the last screen.

## 1. How it happens

A save follows each change by 2 s, so the disk says `running`, with the jar and the program by pid and start.

| What happened | What is left to read | A command under `spyc -r` today |
|---|---|---|
| Terminal killed, `kill -9` or a crash, then the command ended by itself | `running`. The jar has the end for 60 s | `[exited 0]`, **run again** after 60 s (red) |
| The same, but a signal ended it: a `kill`, no memory left | `running`, and the jar's `signal 9` | **Run again** at once: taken for a quit's signal (red) |
| spyc saw the end, then crashed | `ended`, no exit code | **Run again** (red) |
| `^d`, then the session's jar died | Its spyc goes as by a closed terminal: `running` | As the first row (read) |
| It ended, then the machine went down | `running` | **Run again** (red) |
| The machine went down as it ran | `running`, from an earlier boot | **Run again** (red) |
| The machine slept | The 60 s count time awake only | As the first row (read) |
| The save is older than the tab, or saves fail | After `^a R`, the start's mark. For a new tab, nothing | As `running`; a new tab isn't started, and is forgotten after 60 s (read) |
| The session's files copied, both restored | The first restore took the end; the copy says `running` | **Run again** (read) |

In every row a **shell** starts again, which repeats no work. An **agent** goes back to its conversation, and is held if that would send its prompt again. A **`!` command or task** is never started by a restore.

**After a reboot** spyc knows that the command ran and runs no more. Whether it finished, nobody could write.

## 2. The mend

| | A: the jar writes a file in the state directory | B: the jar waits longer | C: the save says what a quit ended |
|---|---|---|---|
| Written | By the jar, at each end | Nothing | By spyc, in the save of a quit or a closed project |
| Read by `spyc -r` | By the jar's pid and start, as a restored tab uses its socket's name again | The usual take-back | With the save |
| Removed | By the first save that says `ended`, or a sweep | The jar goes once its exit is read | By the next save |
| Full or read-only disk | No file: the jar must stay | No matter | The older save stays: `running`, the safe side |
| Half a write | Temporary file, then rename | None | The same, as today |
| Two spycs | One can remove what the other needs | A jar has one owner; the other spyc is a copy, which holds commands | As B |
| Session copied | Lost to the second | Lost to the second | **Covered** |
| Power cut, or a killed jar | Not covered | Not covered | **Covered** |
| Piles up | 200 bytes an end | A process and up to 4 MiB of output for each unread end | Nothing |
| New bytes or fields | A new label in the jar's start | None: a start carries its wait | None: saves have `told_to_end` |
| Last screen | No | **Yes** | No |

**Recommended: C, then B, not A.** A file proves an end only when somebody could write it, so A needs C anyway, and then adds just the exit code after a reboot. A jar that waits while a saved session names it would have to read spyc's files, which a jar never does.

**C.** A quit saves each running tab as `told_to_end`, and `spyc -r` starts those as today. A command saved `running` or `ended` comes back ended once its program has. After `spyc attach` it does already (`BackFrom::Handover`, `open_ended`). The user's shell and an agent start as today. Traps:

- The jar can go between the look and the start, so such a tab is only *taken back* (`ComesBack::FromItsJar`).
- `quit_ended` may take signal 15 or 9 for a quit's only where the save says `told_to_end`.
- A take-back that finds the program running drops `told`, or its next end reads as a quit's.
- `ended` also covers a start that ran nothing. "Nothing says it ran" isn't "it ended": such a save names no jar and no program, and `spyc -r` starts that tab.
- A tab on another host (`restore_far_tab`) and one with jars off need the same rule, and red tests of their own.

**B.** A tab's jar keeps an unread end for 7 days. The clock decides nothing: past it, only the code and the screen are lost. It must not be `UNTIL_READ`, which also blocks a running program once it has printed 4 MiB. The pop-up for jars that no spyc owns already lists and discards ended ones.

**The cost.** After a reboot `npm run dev` waits for a key, as a deploy does. So `:start-held` should offer these tabs too, in its one question.

## 3. What the user sees

The jar has the end: the last screen, and one line under it.

```text
─[1]  zsh  [2]  deploy.sh [exited 0] ── ~/src/shop ─────────────────────────────
release 212 is live

[spyc: this ended while no spyc was here. ^a R runs it again]
```

Nothing has it. The third line comes only when the save is from an earlier boot.

```text
─[1]  zsh  [2]  deploy.sh [exit unknown] ── ~/src/shop ─────────────────────────
spyc: this tab's program ended while no spyc was here, so it wasn't
run again. What it last showed and how it ended weren't kept.
The machine has restarted since: it may not have finished.

^a R runs it again, and :start-held all such tabs of this project.
```

**A shell or an agent** whose end nothing has starts again, the agent in its conversation: no work is repeated. Where the jar has the end, the tab shows it, as within the 60 s today. Where that end is signal 9 or 15 it starts again, as today.

## 4. Older spycs and jars

- **An older spyc, a new save or jar.** It knows `told_to_end` and takes the jar as any other. It still runs a command again, but only once the jar has gone, or after a signal.
- **A new spyc, an older jar.** The jar goes after 60 s, the rule holds and the tab reads `[exit unknown]`.
- **A new spyc, a 3.0 save.** 3.0 saves a quit as `running` too, so the first `spyc -r` after the update leaves the commands of a *quit* session ended, once. Only a new saved field could avoid that, and only for later saves.

## 5. #2743 and #2659

**Neither is closed.** [#2743](https://github.com/Tripstack-Corp/spyc/issues/2743): two restores at once, the claim let go before the start's mark is written. After a crash neither would start a command, but shells, agents and any start after a quit remain. Its mend is the order: mark first. [#2659](https://github.com/Tripstack-Corp/spyc/issues/2659): one look misses a process that still runs. `^a R` and every start that remains still go by that look.

## 6. What changes with it

`docs/features/pane.md` ("After that minute…"), `docs/architecture/tab-states.md` (rows 4, 9, 10 and 14, and "What is so by choice"), and the tests that hold today's rule: `restore_prompts/handed_over.rs`, `an_ended_tab_handed_over_is_not_started_fresh` and `never_twice/random_orders/`.

## Questions for the owner

Answered on 29 December 2026: yes to 1 and 2, on by default and with no setting. 3 is open. On 30 December 2026 the owner had 2 cover a shell and an agent too: one that a save has `ended` stays ended.

1. **May `spyc -r` leave a command that a crash or a reboot ended for you to start, a dev server too?** Recommended: yes. spyc can't tell `npm run dev` from a deploy, and one `:start-held` starts them all.
2. **A tab that read `[exited 0]` before you quit or spyc crashed: does it stay ended?** Today it runs again, by choice after a quit. A save says `ended` for both, so they go together. Recommended: yes.
3. **May a save gain one field, an ended tab's exit code?** Without it such a tab comes back as `[exit unknown]`. Recommended: yes, later; the mend doesn't need it.
