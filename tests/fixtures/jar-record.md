# A jar's record as main's jar writes it before markers

`jar-record-panicked.txt` and `jar-record-held.txt` are records (`<socket>.log`)
written by the `spyc-jar` built from b7650b9bd, the jar 3.0.0-rc.1 would ship
before #1792, on Linux on 2026-12-05. No release before that had a record. Its
lines carry no kind marker: `<secs> spyc-jar <version> pid <pid>: <text>`, and
a panic's message runs on to a line with no header.

- `jar-record-panicked.txt`: `tests/jar_process/record.rs`'s
  `a_jar_whose_thread_panics_ends_and_says_why`, its jar's input thread
  panicking as `SPYC_JAR_PANIC=jar-input` asks.
- `jar-record-held.txt`: `tests/jar_process/contain.rs`'s
  `a_held_jar_ends_with_its_program`, a new image that couldn't resume an
  upgrade holding the program, then ending with it.

Every line such a jar wrote says why it failed, so a spyc reads an unmarked
line with a header as a failure (`docs/JAR_PROTOCOL.md`, "A jar's record").
