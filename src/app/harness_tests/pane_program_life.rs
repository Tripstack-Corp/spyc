//! Guard: a test's pane program lives until its tab closes, never a fixed
//! number of seconds. Under load a test outlives a program that sleeps half
//! a minute: the program ends mid-test, and the tab it was driving ends with
//! it (#1365: a held drag let go, "the strip waits for the release" failing
//! at load 133). A program that needs to run gets `exec tail -f /dev/null`.
//!
//! What it checks, being a line scan: every `sleep` followed by a number in
//! any file under `src/app` but this one. It can't tell a tab's command from
//! other text, so every other such line is named in [`MEANT`], by file, text
//! and count, with why; a count that changes fails, and so does a scan that
//! reads too few files to be reading the right place.
//!
//! What it can't see, which needs reading:
//!
//! - a sleep whose length is a variable or a format argument (`sleep $N`,
//!   `sleep {n}`);
//! - another way to end after a fixed time: `timeout N`, `read -t N`;
//! - a sleep in another language's program: `time.sleep(N)`, or a Rust
//!   `thread::sleep` in a fake program the test builds.

/// The lines with a `sleep N` that aren't a tab's program that ought to
/// live on: a file (its path's last components), text on the line, how many
/// of the file's lines it names, and why. A count that changes either way
/// fails, as `deadline_guard`'s pins do: a new line with the same text is
/// read, not let through.
const MEANT: &[(&str, &str, usize, &str)] = &[
    (
        "app/pane_starts/unseen.rs",
        "sleep 60 & echo $!",
        1,
        "a group's member a unit test reads for a few checks, never a tab's program; \
         its group ends with the test, and the sleep bounds it if the test dies first (#2048)",
    ),
    (
        "harness_tests/jar_start.rs",
        "fi\\nexec sleep 1\\n",
        1,
        "a stand-in jar that ends a second in, never having answered (#1652)",
    ),
    (
        "harness_tests/shell_agents.rs",
        "sleep 1 && {}",
        1,
        "an agent started a second late, on purpose",
    ),
    (
        "app/shell_agents.rs",
        "\"sleep 1\"",
        1,
        "a row of a process table, never run",
    ),
    (
        "app/clipboard.rs",
        "sleep 10",
        1,
        "a clipboard helper serving its selection a while, as `xclip` does",
    ),
    (
        "harness_tests/slow_clipboard.rs",
        "sleep 1000 & echo $! >",
        9,
        "what a clipboard helper waits for, never a tab's program: the test ends it, and \
         the sleep bounds it if the test dies first",
    ),
    (
        "harness_tests/agent_approval.rs",
        "sleep 30",
        1,
        "an agent's screen, as text",
    ),
    (
        "harness_tests/agent_approval.rs",
        "sleep 8",
        2,
        "an agent's screen, as text",
    ),
    (
        "harness_tests/agy_live.rs",
        "sleep 8",
        1,
        "a prompt to a live agent",
    ),
    (
        "harness_tests/agy_live.rs",
        "sleep 40",
        4,
        "a prompt to a live agent",
    ),
    (
        "harness_tests/archive/shell.rs",
        "sleep 30",
        5,
        "a command refused inside an archive, never run",
    ),
    (
        "remote_tab/typed_lines.rs",
        "sleep 0.3",
        1,
        "how long a program takes to clean up once it is asked to end",
    ),
    (
        "mouse/make_menu_tests.rs",
        "@sleep 5",
        1,
        "a Makefile's recipe, never run",
    ),
    (
        "harness_tests/lines_of_several.rs",
        "trap 'sleep 0.2; echo yes",
        1,
        "the moment a program takes to clean up once its tab is closed: it lives until then",
    ),
];

#[test]
fn no_test_pane_program_lives_a_fixed_time() {
    let this = std::path::Path::new(file!());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
    let mut matched = [0usize; MEANT.len()];
    let (mut dirs, mut scanned, mut found) = (vec![root], 0, Vec::new());
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") || path.ends_with(this) {
                continue;
            }
            scanned += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for (i, line) in text.lines().enumerate() {
                let timed = line.match_indices("sleep ").any(|(at, _)| {
                    line[at + "sleep ".len()..].starts_with(|c: char| c.is_ascii_digit())
                });
                if !timed {
                    continue;
                }
                let meant = MEANT
                    .iter()
                    .position(|(file, text, ..)| path.ends_with(file) && line.contains(text));
                match meant {
                    Some(at) => matched[at] += 1,
                    None => found.push(format!("{}:{}", path.display(), i + 1)),
                }
            }
        }
    }
    assert!(
        scanned > 100,
        "only {scanned} files read under src/app: the guard reads the wrong place"
    );
    let moved: Vec<_> = MEANT
        .iter()
        .zip(matched)
        .filter(|((.., count, _), seen)| seen != count)
        .map(|((file, text, count, _), seen)| {
            format!("{file} {text:?}: {seen} lines, pinned at {count}")
        })
        .collect();
    assert!(
        moved.is_empty(),
        "entries of MEANT whose count of lines changed; read each line, then set its count: {moved:?}"
    );
    assert!(
        found.is_empty(),
        "a test's program that ends after a fixed time; give one that must run \
         `exec tail -f /dev/null`, or name the line in MEANT with why: {found:?}"
    );
}
