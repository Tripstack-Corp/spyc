//! SPYC-TRAP `jar-outwait`, as a guard: every time constant in the code
//! that waits on a jar (spyc's jar code, the app's jar modules, and the jar
//! client spyc calls) is either a wait asserted to outlast a parked jar, or
//! listed, by file and name, with the reason it may be shorter (#1444). A new
//! one fails the guard until it is one or the other, and a listed one that's
//! gone fails it too. A reason says what running out costs; none excuses a
//! clock that decides a fact.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Where the waits on a jar are: directories are read whole, test files
    /// and the test jar (`fake.rs`, `test_dir.rs`) left out.
    const SOURCES: [&str; 18] = [
        "src/pane/jar",
        "src/app/pane_starts.rs",
        "src/app/pane_starts/far.rs",
        "src/app/pane_starts/in_flight.rs",
        "src/app/pane_starts/left.rs",
        "src/app/pane_starts/left_ended.rs",
        "src/app/capture_starts.rs",
        "src/app/capture_starts/at_quit.rs",
        "src/app/capture_starts/left.rs",
        "src/app/jar_upgrades.rs",
        "src/app/orphan_jars.rs",
        "src/app/jar_info.rs",
        "src/app/jarred_tasks.rs",
        "src/app/pager_handler/pager_action.rs",
        "crates/spyc-jar/src/client.rs",
        "crates/spyc-jar/src/client/rest.rs",
        "crates/spyc-jar/src/attach.rs",
        "crates/spyc-jar/src/attach",
    ];

    /// Waits asserted to outlast a parked jar, in `src/pane/jar/mod.rs`.
    const OUTWAITS: [(&str, &str); 8] = [
        ("src/pane/jar/mod.rs", "ADOPT_WAIT"),
        ("src/pane/jar/mod.rs", "ENDED_LOCK_WAIT"),
        ("src/pane/jar/mod.rs", "END_HELD_WAIT"),
        ("src/pane/jar/mod.rs", "REBIND_WAIT"),
        ("src/pane/jar/session.rs", "LINK_WAIT"),
        ("src/pane/jar/attach.rs", "TAKEOVER_WAIT"),
        ("src/pane/jar/mod.rs", "WRITE_STALL"),
        ("src/pane/jar/take.rs", "ASK_AGAIN_FOR"),
    ];

    /// The rest, by file and name, with what running out costs.
    const SHORTER: [(&str, &str, &str); 80] = [
        (
            "src/pane/jar/end_held.rs",
            "HUNG_UP_WAIT",
            "a shell's time to end once a restart hung up on it, then it is killed, and its jar's to say first that it is in front: unsaid, it is killed as any program is",
        ),
        (
            "src/pane/jar/kitty_owner.rs",
            "STOP_SHOWS",
            "a stop its jar has sent to show in the program: running out, the tab reads as running, as its program does",
        ),
        (
            "src/pane/jar/kitty_owner.rs",
            "STOP_POLL",
            "how often a take-back looks whether its program has stopped, not a wait",
        ),
        (
            "src/pane/jar/listed.rs",
            "DESCRIBE",
            "a jar listed for another spyc over ssh: running out lists it as giving no answer, and concludes nothing of its program",
        ),
        (
            "src/pane/jar/listed.rs",
            "ALL",
            "all the jars of that list, as `DESCRIBE` is for one",
        ),
        (
            "src/pane/jar/attach/takeover.rs",
            "LOOK_AGAIN",
            "when a client the jar named is looked at once more, not a wait on the jar: naming it still, it refuses an attach with no `-d`, which says to try again in a moment",
        ),
        (
            "src/pane/jar/attach/plain.rs",
            "ENDING_WAIT",
            "a plain spyc's process ending, not a jar: running out takes its session for open, and nothing is taken",
        ),
        (
            "src/pane/jar/attach/plain.rs",
            "MOVED_WAIT",
            "a session's jar to show at its name: running out attaches nothing and says to attach again",
        ),
        (
            "src/pane/jar/remote/pace.rs",
            "FIRST",
            "the first pause between tries at another host, not a wait on its jar: the tries go on",
        ),
        (
            "src/pane/jar/remote/pace.rs",
            "MOST",
            "the longest pause between tries at another host, not a wait on its jar",
        ),
        (
            "src/pane/jar/remote/pace.rs",
            "HELD",
            "the longest pause between tries at a jar there that an earlier connection holds, not a wait on it",
        ),
        (
            "src/pane/jar/remote/pace.rs",
            "HELD_FOR",
            "how long such a jar is asked at those short pauses: running out, it is asked less often",
        ),
        (
            "src/pane/jar/remote/folder.rs",
            "WAIT",
            "a key's ask which folder a program is in: running out reads nothing and says so, and the key can be pressed again",
        ),
        (
            "src/pane/jar/remote/end.rs",
            "END_GRACE",
            "a program's time to end before it is killed, as a local tab's restart gives",
        ),
        (
            "src/pane/jar/attach.rs",
            "TERM_GRACE",
            "how long a takeover lets a client it sent SIGTERM end before SIGKILL: a client's end, not a jar's answer",
        ),
        (
            "src/pane/jar/attach.rs",
            "UPGRADE_WAIT",
            "a session's spyc restarting, not a jar: running out says why and attaches nothing",
        ),
        (
            "src/pane/jar/attach.rs",
            "TAKEOVER_POLL",
            "how often a takeover looks at the jar, not a wait",
        ),
        (
            "src/pane/jar/attach/who_has.rs",
            "LOOK_AGAIN",
            "a client just detached given a moment to go, not a jar's answer: one still named is asked about",
        ),
        (
            "src/pane/jar/described.rs",
            "ASK_WAIT",
            "a take-back's ask who owns its jar: running out is no answer, and the jar is asked again",
        ),
        (
            "src/pane/jar/link/acks.rs",
            "EVERY",
            "the least time between two answers to small pieces of output, not a wait",
        ),
        (
            "src/pane/jar/link/silence.rs",
            "ASK_AFTER",
            "how long a jar is silent before its reader pings it, not a wait",
        ),
        (
            "src/pane/jar/link/silence.rs",
            "ANSWER_DUE",
            "how long a jar is silent after a ping before its tab says so: it decides that label, which says only that, never the connection, and the jar's next frame clears it",
        ),
        (
            "src/pane/jar/link.rs",
            "GOING_WAIT",
            "how long a jar whose connection ended with its files gone is given for its process to go too: running out reads that it runs, which its process says, and takes the tab back, which finds it gone if it goes later",
        ),
        (
            "src/pane/jar/link.rs",
            "EXIT_WAIT",
            "shutdown's wait for an exit report: running out leaves the jar to end its program alone, and quitting doesn't hang",
        ),
        (
            "src/pane/jar/link/input.rs",
            "ROOM_POLL",
            "how often a jarred tab's input looks for room on its connection, not a wait: the wait ends when the connection does",
        ),
        (
            "src/pane/jar/link/input.rs",
            "INBOX_POLL",
            "how often input the jar refused, its inbox full, looks for room there again, not a wait: the jar's answer decides, and the wait ends when the connection does",
        ),
        (
            "src/pane/jar/link/input.rs",
            "WRITE_OVER",
            "how long a tab's own writer has to fail its last write once the connection has ended, not a wait on the jar: running out holds the input back, and the tab says so",
        ),
        (
            "src/pane/jar/quit_ended.rs",
            "REAP_WAIT",
            "a restore's wait for a jar to say how its ended program ended: running out takes the jar back, and the tab shows the exit once it comes",
        ),
        (
            "src/pane/jar/mod.rs",
            "UPGRADE_WAIT",
            "spyc's wait for a jar's answer to an upgrade: asserted beside it to outlast the jar's longest answer (`UPGRADE_AT_MOST`)",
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
            "START_NOTICE",
            "when a starting tab says its program hasn't started; the wait goes on, decided by \
             the jar's exit, never by it",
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
            "the jar's own hold, which spyc's answer waits out (decision M); running out ends the jar, its tab `jar lost`",
        ),
        (
            "src/pane/jar/place.rs",
            "ENDING_LOOK",
            "one look at a jar whose connection ended: no answer concludes nothing, and the lock is read again",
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
            "src/pane/jar/session/stop.rs",
            "STOP_GRACE",
            "the program of a jar being ended, not a wait on a jar: past it the jar kills that program",
        ),
        (
            "src/pane/jar/shutdown.rs",
            "SHUTDOWN_WAIT",
            "a session's spyc quitting, not a wait on a jar: running out says it hasn't ended, and nothing is lost",
        ),
        (
            "src/pane/jar/session.rs",
            "FORGET_WAIT",
            "a shutdown's wait for another session's start, not a jar: running out leaves the ended session's token for the sweep",
        ),
        (
            "src/pane/jar/session/own_link.rs",
            "LINK_RETRY",
            "how long spyc leaves its own jar between tries to link to it, not a wait: the tries end when nothing says the jar runs",
        ),
        (
            "src/pane/jar/shutdown.rs",
            "SHUTDOWN_POLL",
            "how often `spyc shutdown` looks for the session's spyc to end, not a wait",
        ),
        (
            "src/pane/jar/shutdown.rs",
            "COLLECT_WAIT",
            "how long `spyc shutdown` gives an ended session's jar to hand its exit over and end: running out says the jar still holds the name, as its lock does; and a tab's jar to say whether its program runs: running out says that it may",
        ),
        (
            "src/pane/jar/shutdown.rs",
            "ENDED_LOOK",
            "whether a jar holds only its spyc's exit, looked at before a restore takes its name, and whether the terminal attached to it takes that exit: running out leaves the jar its name, and the restore takes another",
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
            "src/pane/jar/snapshots/carried.rs",
            "AGAIN_AFTER",
            "when a link that gave a snapshot up is sent one again, not a wait on its jar: on one still too slow it can cost its host's tabs their leases once",
        ),
        (
            "src/pane/jar/snapshots/carried.rs",
            "AGAIN_AT_MOST",
            "the longest `AGAIN_AFTER` grows to",
        ),
        (
            "src/pane/jar/snapshots/carried.rs",
            "BUDGET",
            "whether a far jar is sent a snapshot, not a wait: one passed over leaves a take-back more of the jar's log to replay, and one sent that takes longer can cost its host's tabs their leases, as before #2834",
        ),
        (
            "src/pane/jar/store.rs",
            "UNTOUCHED",
            "the store's sweep age, not a wait; an entry a running spyc holds is never swept",
        ),
        (
            "src/pane/jar/store.rs",
            "BINARY_POLL",
            "how often a start waiting on the store asks whether to wait on, not a wait",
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
            "src/pane/jar/take.rs",
            "ASK_AGAIN_EVERY",
            "how often a judge of a saved session asks its jars again, not a wait: the wait is `ASK_AGAIN_FOR`",
        ),
        (
            "src/pane/jar/orphans.rs",
            "HOLDS_WAIT",
            "how long the look waits for a running spyc to say which jars it holds: it waits on a spyc, not a jar, and a spyc that hasn't answered keeps them",
        ),
        (
            "src/app/pane_starts.rs",
            "ASK_OWNER",
            "how long `^a R` waits for a jar to say who owns it, or for one on its way out to go, before it asks: a bound only, the restart's worker asks and looks again",
        ),
        (
            "src/app/pane_starts.rs",
            "END_WAIT",
            "the grace a stand-in or a pane nothing will show has to end: a lapsed pane's connection is cut first, so it signals no jar",
        ),
        (
            "src/app/capture_starts.rs",
            "END_WAIT",
            "the grace a stand-in or a host nothing will read has to end, and each task's and capture's program at a quit: a lapsed host's connection is cut first, so it signals no jar",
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
        (
            "crates/spyc-jar/src/client/rest.rs",
            "ASK_EVERY",
            "how often a read of a message's rest asks whether its tab is still wanted, not a wait",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "ATTACH_WAIT",
            "a terminal's wait to attach: running out attaches nothing, leaves the session as it is and says so, and the user can attach again",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "ANSWER_REST",
            "an attached client's wait on its terminal, never on its jar: running out takes an answer's start for typed",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "ATTACH_PING",
            "how often an attached client pings its jar, not a wait",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "WRITE_STALL",
            "an attached client's wait on a write: asserted beside it to outlast a parked jar (`PARKED_AT_MOST`)",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "DESCRIBE_PATIENCE",
            "when a client that waits for its jar says so: asserted beside it to outlast a parked jar, and the wait goes on",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "SIZE_POLL",
            "how often an attached client looks at its window's size, not a wait",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "RECONNECT_RETRY",
            "how often a client its jar dropped asks it again, not a wait",
        ),
        (
            "crates/spyc-jar/src/attach.rs",
            "HOLD_LOOK",
            "how often a debug build's held keys look for a test's word to go on, not a wait on a jar",
        ),
        (
            "crates/spyc-jar/src/attach/typed.rs",
            "INPUT_RETRY",
            "how often what was typed goes again to a jar whose inbox was full, not a wait: the jar's answer decides, and it ends with the connection",
        ),
    ];

    /// Whether `attrs` hold `#[cfg(test)]`.
    fn test_only(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test")
        })
    }

    /// Whether `ty` is a `Duration`, by any path to it, or an array of them.
    fn is_duration(ty: &syn::Type) -> bool {
        match ty {
            syn::Type::Path(p) => p
                .path
                .segments
                .last()
                .is_some_and(|s| s.ident == "Duration"),
            syn::Type::Array(a) => is_duration(&a.elem),
            _ => false,
        }
    }

    /// Production items of a parsed file: what a visitor sees once every
    /// `#[cfg(test)]` item is left out, read from the syntax, so a string in
    /// a test module (`"{"`) can't hide what follows it.
    #[derive(Default)]
    struct Scan {
        consts: Vec<String>,
        /// The function each call is in, with whether its wait is written
        /// inline (not a named constant).
        ends: Vec<(String, bool)>,
        within: String,
    }

    impl<'a> syn::visit::Visit<'a> for Scan {
        fn visit_item_mod(&mut self, m: &'a syn::ItemMod) {
            if !test_only(&m.attrs) {
                syn::visit::visit_item_mod(self, m);
            }
        }
        fn visit_item_impl(&mut self, i: &'a syn::ItemImpl) {
            if !test_only(&i.attrs) {
                syn::visit::visit_item_impl(self, i);
            }
        }
        fn visit_item_fn(&mut self, f: &'a syn::ItemFn) {
            if !test_only(&f.attrs) {
                let outer = std::mem::replace(&mut self.within, f.sig.ident.to_string());
                syn::visit::visit_item_fn(self, f);
                self.within = outer;
            }
        }
        fn visit_impl_item_fn(&mut self, f: &'a syn::ImplItemFn) {
            if !test_only(&f.attrs) {
                let outer = std::mem::replace(&mut self.within, f.sig.ident.to_string());
                syn::visit::visit_impl_item_fn(self, f);
                self.within = outer;
            }
        }
        fn visit_item_const(&mut self, c: &'a syn::ItemConst) {
            if !test_only(&c.attrs) {
                if is_duration(&c.ty) {
                    self.consts.push(c.ident.to_string());
                }
                syn::visit::visit_item_const(self, c);
            }
        }
        fn visit_impl_item_const(&mut self, c: &'a syn::ImplItemConst) {
            if is_duration(&c.ty) {
                self.consts.push(c.ident.to_string());
            }
            syn::visit::visit_impl_item_const(self, c);
        }
        fn visit_expr_method_call(&mut self, call: &'a syn::ExprMethodCall) {
            if ENDS.iter().any(|m| call.method == m) {
                let inline = !matches!(call.args.first(), Some(syn::Expr::Path(_)));
                self.ends.push((self.within.clone(), inline));
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }

    /// The production items of `src`, parsed. Fails closed: a file that
    /// doesn't parse fails the guard.
    fn scan(path: &str, src: &str) -> Scan {
        use syn::visit::Visit as _;
        let file = syn::parse_file(src).unwrap_or_else(|e| panic!("{path} doesn't parse: {e}"));
        let mut scan = Scan::default();
        scan.visit_file(&file);
        scan
    }

    /// The names of the time constants in `src`'s production items.
    fn time_consts(src: &str) -> Vec<String> {
        scan("a source", src).consts
    }

    /// Every (file, name) of a time constant under `sources` in `root`.
    fn found(root: &Path, sources: &[&str]) -> BTreeSet<(String, String)> {
        read(root, sources)
            .0
            .into_iter()
            .flat_map(|file| {
                let src = std::fs::read_to_string(root.join(&file)).unwrap();
                time_consts(&src)
                    .into_iter()
                    .map(move |name| (file.clone(), name))
            })
            .collect()
    }

    /// The production files `sources` name under `root`, a directory's at
    /// every depth, and the directories walked.
    fn read(root: &Path, sources: &[&str]) -> (Vec<String>, Vec<String>) {
        let (mut files, mut walked) = (Vec::new(), Vec::new());
        for source in sources {
            if !root.join(source).is_dir() {
                files.push((*source).to_string());
                continue;
            }
            let mut dirs = vec![(*source).to_string()];
            while let Some(dir) = dirs.pop() {
                for entry in std::fs::read_dir(root.join(&dir)).unwrap() {
                    let path = entry.unwrap().path();
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    let rel = format!("{dir}/{name}");
                    let test =
                        name.ends_with("tests.rs") || name == "fake.rs" || name == "test_dir.rs";
                    if path.is_dir() {
                        dirs.push(rel);
                    } else if path.extension().is_some_and(|x| x == "rs") && !test {
                        files.push(rel);
                    }
                }
                walked.push(dir);
            }
        }
        (files, walked)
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
        // Fails closed: the scan walks a source directory's subdirectories.
        assert!(
            read(root, &SOURCES)
                .1
                .iter()
                .any(|d| d == "src/pane/jar/place"),
            "the scan never walked src/pane/jar/place"
        );
        // Fails closed: the scan reaches every source, the app's included.
        for (file, name) in [
            ("src/pane/jar/mod.rs", "WRITE_STALL"),
            ("src/app/jar_upgrades.rs", "BUSY_RETRY"),
            ("crates/spyc-jar/src/client.rs", "DESCRIBE_WAIT"),
            ("crates/spyc-jar/src/attach.rs", "ATTACH_WAIT"),
            ("crates/spyc-jar/src/attach/typed.rs", "INPUT_RETRY"),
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

    /// The calls that wait on a pane's end, its jar's included.
    const ENDS: [&str; 5] = [
        "end_off_loop",
        "shutdown",
        "shutdown_detached",
        "shutdown_or_leave",
        "shutdown_reporting",
    ];

    /// Waits on a pane's end written inline in `src/app`, by file and the
    /// function they are in, with what running out costs.
    const INLINE: [(&str, &str, &str); 2] = [
        (
            "src/app/run.rs",
            "end_at_quit",
            "quitting's grace for each tab's program to end on a terminate before it is \
             killed, through its jar for a jarred one: running out kills it, as quitting \
             means to",
        ),
        (
            "src/app/projects.rs",
            "forget_project",
            "a closed project's overlay, ended off the loop: running out kills it, as closing \
             means to",
        ),
    ];

    /// Every production `.rs` under `src/app` in `root`, test files left out.
    fn app_sources(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut dirs = vec![root.join("src/app")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    if name != "harness_tests" {
                        dirs.push(path);
                    }
                } else if path.extension().is_some_and(|x| x == "rs") && !name.ends_with("tests.rs")
                {
                    let rel = path.strip_prefix(root).unwrap().display().to_string();
                    found.push(rel);
                }
            }
        }
        found.sort();
        found
    }

    /// A wait on a pane's end anywhere in `src/app` is a named one in a file
    /// the guard reads, or listed inline with its reason. Fails closed: it
    /// must find both inline waits and the named ones.
    #[test]
    fn every_wait_on_a_panes_end_in_the_app_is_read_or_listed() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (mut inline, mut named) = (BTreeSet::new(), Vec::new());
        for file in app_sources(root) {
            let src = std::fs::read_to_string(root.join(&file)).unwrap();
            for (within, is_inline) in scan(&file, &src).ends {
                if is_inline {
                    inline.insert((file.clone(), within));
                } else {
                    named.push(file.clone());
                }
            }
        }
        let listed: BTreeSet<_> = INLINE
            .iter()
            .map(|(f, t, _)| ((*f).to_string(), (*t).to_string()))
            .collect();
        assert!(
            inline.iter().any(|(f, _)| f == "src/app/run.rs")
                && inline.iter().any(|(f, _)| f == "src/app/projects.rs"),
            "premise: the scan finds the inline waits in run.rs and projects.rs: {inline:?}"
        );
        assert_eq!(
            inline, listed,
            "an inline wait on a pane's end, unlisted or gone"
        );
        assert!(!named.is_empty(), "premise: the scan finds named waits");
        let unread: Vec<_> = named
            .iter()
            .filter(|f| !SOURCES.contains(&f.as_str()))
            .collect();
        assert!(
            unread.is_empty(),
            "a named wait on a pane's end in a file the guard doesn't read: {unread:?}"
        );
    }

    /// The guard sees a wait it doesn't list, in a file it reads, whatever
    /// its type is written as, and keys each by its file: one of a listed
    /// name in another file is unlisted, as the two `UPGRADE_WAIT`s once
    /// shared a reason. It reads the syntax, not lines: a wait after a test
    /// module whose text holds an unmatched brace (as `src/app/pane_starts.rs`'s
    /// `"jar::Spec {"` does) was dropped with the module by a line scan.
    #[test]
    fn a_planted_wait_fails_the_guard() {
        let planted = "const PLANTED: std::time::Duration = std::time::Duration::from_secs(9);\n\
                       pub(super) const ARRAY: [Duration; 2] = [Duration::ZERO, Duration::ZERO];\n\
                       const ENDING_WAIT: Duration = Duration::from_secs(2);\n\
                       const NOT_A_WAIT: usize = 3;\n\
                       #[cfg(test)]\n\
                       mod tests {\n\
                       const IN_A_TEST: Duration = Duration::ZERO;\n\
                       const BRACE: &str = \"{\";\n\
                       }\n\
                       const AFTER_THE_TESTS: Duration = Duration::from_secs(1);\n\
                       fn ends(p: Pane) { p.shutdown_detached(Duration::from_millis(1)); }\n";
        let dir = super::super::test_dir::TestDir::new("jwg");
        std::fs::create_dir_all(dir.path().join("src/app")).unwrap();
        std::fs::write(dir.path().join("src/app/jar_info.rs"), planted).unwrap();
        let seen = found(dir.path(), &["src/app/jar_info.rs"]);
        let listed = listed();
        let unlisted: Vec<_> = seen.difference(&listed).map(|(_, n)| n.as_str()).collect();
        assert_eq!(
            unlisted,
            ["AFTER_THE_TESTS", "ARRAY", "ENDING_WAIT", "PLANTED"],
            "a wait after a test module whose text holds an open brace is a wait too"
        );
        assert_eq!(
            scan("planted", planted).ends,
            [("ends".to_string(), true)],
            "an inline wait on a pane's end, after the tests"
        );
    }

    /// A production file in a subdirectory of a source directory the guard
    /// reads whole is read too.
    #[test]
    fn a_wait_in_a_subdirectory_is_seen() {
        let dir = super::super::test_dir::TestDir::new("jwp");
        std::fs::create_dir_all(dir.path().join("src/pane/jar/sub")).unwrap();
        std::fs::write(
            dir.path().join("src/pane/jar/sub/new.rs"),
            "const NESTED_WAIT: Duration = Duration::from_secs(9);\n",
        )
        .unwrap();
        let seen = found(dir.path(), &["src/pane/jar"]);
        assert!(
            seen.iter().any(|(_, n)| n == "NESTED_WAIT"),
            "a wait in src/pane/jar/sub/ went unseen: {seen:?}"
        );
    }
}
