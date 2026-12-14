# A jar's record, as fixtures

`jar-record-panicked.txt` and `jar-record-held.txt` are records (`<socket>.log`)
that a `spyc-jar` built from #1792's branch wrote on Linux on 2026-12-05,
before 3.0.0-rc.1 was built. Each line is
`<secs> spyc-jar <version> pid <pid> <kind>: <text>`, its kind `failure` or
`program-end`, and a panic's message takes a line each, every one with the
header.

- `jar-record-panicked.txt`: `tests/jar_process/record.rs`'s
  `a_jar_whose_thread_panics_ends_and_says_why`, its jar's input thread
  panicking as `SPYC_JAR_PANIC=jar-input` asks.
- `jar-record-held.txt`: `tests/jar_process/contain.rs`'s
  `a_held_jar_records_how_its_program_ended`, a new image that couldn't resume
  an upgrade holding the program, then recording how it ended.

They stand in for 3.0.0-rc.1's records: once rc.1 is built, records an rc.1 jar
writes in the same two tests replace them, so
`src/pane/jar/link.rs`'s `a_record_a_jar_wrote_reads_by_its_markers` reads
what a released jar wrote.
