//! SPYC-TRAP `jar-outwait`, as a guard: every time constant in the code
//! that waits on a jar (spyc's jar code, the app's jar modules, and the jar
//! client spyc calls) is either a wait asserted to outlast a parked jar, or
//! listed, by file and name, with the reason it may be shorter (the 3.0
//! review, C8). A new one fails the guard until it is one or the other, and
//! a listed one that's gone fails it too. A reason says what running out
//! costs; none excuses a clock that decides a fact.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Where the waits on a jar are: directories are read whole, test files
    /// and the test jar (`fake.rs`, `test_dir.rs`) left out.
    const SOURCES: [&str; 9] = [
        "src/pane/jar",
        "src/app/pane_starts.rs",
        "src/app/capture_starts.rs",
        "src/app/jar_upgrades.rs",
        "src/app/orphan_jars.rs",
        "src/app/jarless.rs",
        "src/app/jar_info.rs",
        "src/app/jarred_tasks.rs",
        "crates/spyc-jar/src/client.rs",
    ];

    /// Waits asserted to outlast a parked jar, in `src/pane/jar/mod.rs`.
    const OUTWAITS: [(&str, &str); 5] = [
        ("src/pane/jar/mod.rs", "ADOPT_WAIT"),
        ("src/pane/jar/mod.rs", "END_HELD_WAIT"),
        ("src/pane/jar/session.rs", "LINK_WAIT"),
        ("src/pane/jar/attach.rs", "TAKEOVER_WAIT"),
        ("src/pane/jar/mod.rs", "WRITE_STALL"),
    ];

    /// The rest, by file and name, with what running out costs.
    const SHORTER: [(&str, &str, &str); 36] = [
        (
            "src/pane/jar/attach.rs",
            "UPGRADE_WAIT",
            "a session's spyc restarting, not a jar: running out attaches anyway",
        ),
        (
            "src/pane/jar/attach.rs",
            "TAKEOVER_POLL",
            "how often a takeover looks at the jar, not a wait",
        ),
        (
            "src/pane/jar/link.rs",
            "ANSWER_DUE",
            "how long a jar is silent after a ping before its tab says so: it decides that label, which says only that, never the connection, and the jar's next frame clears it",
        ),
        (
            "src/pane/jar/link.rs",
            "EXIT_WAIT",
            "shutdown's wait for an exit report: running out leaves the jar to end its program alone, and quitting doesn't hang",
        ),
        (
            "src/pane/jar/link.rs",
            "ROOM_POLL",
            "how often a jarred tab's input looks for room on its connection, not a wait: the wait ends when the connection does",
        ),
        (
            "src/pane/jar/mod.rs",
            "UPGRADE_WAIT",
            "spyc's wait for a jar's answer to an upgrade: asserted beside it to outlast the jar's longest answer (`UPGRADE_AT_MOST`)",
        ),
        (
            "src/pane/jar/mod.rs",
            "ENDING_WAIT",
            "a restart's wait for the last jar to end: running out starts nothing and says what was seen (`still runs`, `can't tell`), `[not started]`, and `^a R` tries again",
        ),
        (
            "src/pane/jar/mod.rs",
            "ENDING_POLL",
            "how often a restart looks for the last jar to end, not a wait",
        ),
        (
            "src/pane/jar/mod.rs",
            "ANSWER_TRY",
            "each try to reach a starting jar, within the start's hold, not a wait",
        ),
        (
            "src/pane/jar/mod.rs",
            "PING_EVERY",
            "how often spyc speaks: asserted inside the jar's deadline",
        ),
        (
            "src/pane/jar/orphans.rs",
            "HANGUP_GRACE",
            "how long a discarded program has to end on a hangup before it is killed: not a wait on the jar",
        ),
        (
            "src/pane/jar/orphans.rs",
            "DISCARD_WAIT",
            "a discard's wait on a jar no spyc owns: running out fails the discard, said to the user, the jar left running",
        ),
        (
            "src/pane/jar/orphans.rs",
            "DISCARD_POLL",
            "how often a discard looks for the program's exit, not a wait",
        ),
        (
            "src/pane/jar/place.rs",
            "HOLD",
            "the jar's own hold, which spyc's answer waits out (decision M); running out ends the jar, its tab `[jar lost]`",
        ),
        (
            "src/pane/jar/place.rs",
            "SWEEP_AFTER",
            "how young a socket is left unjudged; its lock judges it, not a wait",
        ),
        (
            "src/pane/jar/repaint.rs",
            "REPAINT_HOLD",
            "how long a repaint holds a size a row off, not a wait on a jar",
        ),
        (
            "src/pane/jar/session.rs",
            "WATCH_IDLE",
            "the own-jar watcher's wait between frames: the jar holds no deadline over a program",
        ),
        (
            "src/pane/jar/session.rs",
            "START_POLL",
            "how often a handover looks for its session jar, not a wait",
        ),
        (
            "src/pane/jar/shutdown.rs",
            "SHUTDOWN_WAIT",
            "a session's spyc quitting, not a wait on a jar: running out says it hasn't ended, and nothing is lost",
        ),
        (
            "src/pane/jar/shutdown.rs",
            "SHUTDOWN_POLL",
            "how often `spyc shutdown` looks for the session's spyc to end, not a wait",
        ),
        (
            "src/pane/jar/snapshots.rs",
            "QUIET",
            "when a snapshot is taken, not a wait",
        ),
        (
            "src/pane/jar/snapshots.rs",
            "WHILE_FLOWING",
            "when a snapshot is taken, not a wait",
        ),
        (
            "src/pane/jar/store.rs",
            "UNTOUCHED",
            "the store's sweep age, not a wait; an entry a running spyc holds is never swept",
        ),
        (
            "src/pane/jar/store.rs",
            "BUILD_INFO_WAIT",
            "a store binary's first run, not a jar's: running out falls back to the binary beside spyc, said to the user as a copy that may be slow, not broken",
        ),
        (
            "src/pane/jar/store.rs",
            "BUILD_INFO_POLL",
            "how often a store binary's `build-info` is looked at, not a wait",
        ),
        (
            "src/pane/jar/take.rs",
            "LET_GO_POLL",
            "how often a retake asks a jar whether it let a connection go, not a wait",
        ),
        (
            "src/pane/jar/take.rs",
            "LET_GO_RESTORING",
            "a restore's wait for a connection of this spyc's to go, past the jar's deadline for a silent owner: only the jar still saying so concludes, and a parked jar, silent, is asked again",
        ),
        (
            "src/app/pane_starts.rs",
            "ASK_OWNER",
            "how long `^a R` waits for a jar to say who owns it before it asks: a bound only, the restart's worker asks again",
        ),
        (
            "src/app/pane_starts.rs",
            "END_WAIT",
            "the grace a stand-in or a pane nothing will show has to end: a lapsed pane's connection is cut first, so it signals no jar",
        ),
        (
            "src/app/capture_starts.rs",
            "END_WAIT",
            "the grace a stand-in or a host nothing will read has to end: a lapsed host's connection is cut first, so it signals no jar",
        ),
        (
            "src/app/jar_upgrades.rs",
            "BUSY_RETRY",
            "pauses before a busy jar is asked again, not a wait: the jar's own answer decides",
        ),
        (
            "crates/spyc-jar/src/client.rs",
            "REST_OF_FRAME",
            "the rest of a frame once its first byte is in: a jar mid-frame is writing (SPYC-TRAP `jar-frame-whole`)",
        ),
        (
            "crates/spyc-jar/src/client.rs",
            "WELCOME_WAIT",
            "the least a connection waits for its welcome; the caller's own deadline bounds the whole wait",
        ),
        (
            "crates/spyc-jar/src/client.rs",
            "DESCRIBE_WAIT",
            "a lookup's wait: every caller takes no answer as no answer, asking again or doing nothing, never a jar gone",
        ),
        (
            "crates/spyc-jar/src/client.rs",
            "DESCRIBE_POLL",
            "how often a lookup looks for its answer, not a wait",
        ),
        (
            "crates/spyc-jar/src/client.rs",
            "CONNECT_RETRY",
            "how often a client tries again to reach a jar, not a wait",
        ),
    ];

    /// The names of the time constants in `src`'s production half: a
    /// `Duration`, by any path to it, or an array of them.
    fn time_consts(src: &str) -> Vec<String> {
        let src = crate::guard_support::production_half(src);
        src.lines()
            .filter_map(|line| {
                let (head, rest) = line.split_once(": ")?;
                let name = head.trim_start().split("const ").nth(1)?;
                let ty = rest.split('=').next()?.trim().trim_start_matches('[');
                let ty = ty.split(';').next()?.trim();
                (ty == "Duration" || ty.ends_with("::Duration")).then(|| name.trim().to_string())
            })
            .collect()
    }

    /// Every (file, name) of a time constant under `sources` in `root`.
    fn found(root: &Path, sources: &[&str]) -> BTreeSet<(String, String)> {
        let mut files = Vec::new();
        for source in sources {
            let path = root.join(source);
            if path.is_dir() {
                for entry in std::fs::read_dir(&path).unwrap() {
                    let file = entry.unwrap().path();
                    let name = file.file_name().unwrap().to_string_lossy().into_owned();
                    let test =
                        name.ends_with("tests.rs") || name == "fake.rs" || name == "test_dir.rs";
                    if file.extension().is_some_and(|x| x == "rs") && !test {
                        files.push(format!("{source}/{name}"));
                    }
                }
            } else {
                files.push((*source).to_string());
            }
        }
        files
            .into_iter()
            .flat_map(|file| {
                let src = std::fs::read_to_string(root.join(&file)).unwrap();
                time_consts(&src)
                    .into_iter()
                    .map(move |name| (file.clone(), name))
            })
            .collect()
    }

    /// The listed ones, by file and name.
    fn listed() -> BTreeSet<(String, String)> {
        OUTWAITS
            .iter()
            .copied()
            .chain(SHORTER.iter().map(|(f, n, _)| (*f, *n)))
            .map(|(f, n)| (f.to_string(), n.to_string()))
            .collect()
    }

    #[test]
    fn every_wait_on_a_jar_outlasts_it_or_says_why_not() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let found = found(root, &SOURCES);
        // Fails closed: the scan reaches every source, the app's included.
        for (file, name) in [
            ("src/pane/jar/mod.rs", "WRITE_STALL"),
            ("src/app/jar_upgrades.rs", "BUSY_RETRY"),
            ("crates/spyc-jar/src/client.rs", "DESCRIBE_WAIT"),
        ] {
            assert!(
                found.contains(&(file.into(), name.into())),
                "premise: the scan finds {name} in {file}"
            );
        }
        assert_eq!(
            found,
            listed(),
            "a time constant that waits on a jar outlasts a parked jar, or says why it needn't"
        );
        let asserted = std::fs::read_to_string(root.join("src/pane/jar/mod.rs")).unwrap();
        for (_, name) in OUTWAITS {
            assert!(
                asserted.contains(&format!("assert!(outwaits_a_parked_jar({name}))")),
                "{name} is asserted to outlast a parked jar"
            );
        }
    }

    /// The guard sees a wait it doesn't list, in a file it reads, whatever
    /// its type is written as, and keys each by its file: one of a listed
    /// name in another file is unlisted, as the two `UPGRADE_WAIT`s once
    /// shared a reason.
    #[test]
    fn a_planted_wait_fails_the_guard() {
        let planted = "const PLANTED: std::time::Duration = std::time::Duration::from_secs(9);\n\
                       pub(super) const ARRAY: [Duration; 2] = [Duration::ZERO, Duration::ZERO];\n\
                       const ENDING_WAIT: Duration = Duration::from_secs(2);\n\
                       const NOT_A_WAIT: usize = 3;\n";
        let dir = super::super::test_dir::TestDir::new("jwg");
        std::fs::create_dir_all(dir.path().join("src/app")).unwrap();
        std::fs::write(dir.path().join("src/app/jarless.rs"), planted).unwrap();
        let seen = found(dir.path(), &["src/app/jarless.rs"]);
        let unlisted: Vec<_> = seen
            .difference(&listed())
            .map(|(_, n)| n.as_str())
            .collect();
        assert_eq!(unlisted, ["ARRAY", "ENDING_WAIT", "PLANTED"]);
    }
}
