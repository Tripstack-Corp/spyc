//! A tab taken back from a real jar kept as one on another host is, its
//! snapshot older than what was printed (#2834): nothing of its screen or its
//! scrollback is lost. The jar runs here, and the tab takes it as another
//! host's.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, PoisonError};
    use std::time::Duration;

    use spyc_jar::proto::{Msg, SNAPSHOT_BINARY, SNAPSHOT_VT, Snapshot};

    use super::super::test_dir::{TestDir, built_jar};
    use super::super::tests::{place_in, short_dir, spawn_in, waited_for};
    use super::super::{Place, place, snapshots, take, tokens};
    use crate::pane::engine::Engine as _;
    use crate::pane::pty_host::PtyHost;
    use crate::pane::{Pane, PaneEngine};
    use crate::remote::far_jar;
    use crate::test_programs;

    const WAIT: Duration = Duration::from_secs(5);
    const SIZE: (u16, u16) = (24, 80);
    const ROWS: usize = 10_000;
    const FAR: Option<&str> = Some("far");

    /// A `spyc-jar` in `dir` that runs `jar` with `flags` beside its own.
    fn jar_with(dir: &Path, jar: &Path, flags: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let made = dir.join("far-jar");
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = --wire ] && set -- \"$@\" {flags}\nexec '{}' \"$@\"\n",
            jar.display()
        );
        crate::fork_lock::write_file(&made, text).unwrap();
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o755)).unwrap();
        made
    }

    /// A jar whose program prints each of the files `parts` once the one of
    /// its number and `.go` is there.
    struct Far {
        dir: TestDir,
        place: Place,
        socket: PathBuf,
    }

    impl Far {
        fn new(jar: &Path, flags: &str, parts: &[&[u8]]) -> Self {
            let dir = short_dir();
            let mut script = String::from("stty -opost\n");
            for (i, part) in parts.iter().enumerate() {
                let file = dir.path().join(i.to_string());
                std::fs::write(&file, part).unwrap();
                let held = test_programs::held_until(&dir.path().join(format!("{i}.go")));
                writeln!(script, "{held}\ncat {} || exit 1", file.display()).unwrap();
            }
            let run = dir.path().join("run");
            let place = place_in(dir.path(), jar_with(dir.path(), jar, flags));
            let host =
                spawn_in(&place, &test_programs::runs_once_written(&run), dir.path()).unwrap();
            let socket = host.jar_socket().unwrap().to_path_buf();
            std::fs::write(run, script).unwrap();
            host.sever_jar();
            std::mem::forget(host);
            Self { dir, place, socket }
        }

        fn field(&self, key: &str) -> String {
            spyc_jar::client::describe(&self.socket)
                .unwrap_or_default()
                .into_iter()
                .find(|(k, _)| k == key)
                .map_or_default(|(_, v)| v)
        }

        /// The number before `word` in what the jar says of its log.
        fn log(&self, word: &str) -> u64 {
            let log = self.field("log");
            let words: Vec<&str> = log.split([' ', ',']).collect();
            let at = words.iter().position(|w| *w == word);
            at.and_then(|at| words[at - 1].parse().ok())
                .unwrap_or_else(|| panic!("no {word} in {log:?}"))
        }

        /// Have the program print part `i`, and wait until the jar has all of
        /// `printed` bytes.
        fn prints(&self, i: usize, printed: usize) {
            std::fs::write(self.dir.path().join(format!("{i}.go")), "").unwrap();
            waited_for("the program to print", || {
                spyc_jar::client::describe(&self.socket).is_ok()
                    && self.log("printed") == printed as u64
            });
        }

        /// Wait until the jar's snapshot is of the first `offset` bytes.
        fn copied_at(&self, offset: usize) {
            waited_for("the snapshot", || {
                self.field("snapshots") == format!("1@{offset} 2@{offset}")
            });
        }

        fn owned_by_none(&self) {
            waited_for("the jar to hear its owner go", || {
                self.field("owner").starts_with("none")
            });
        }

        fn owner(&self) -> (spyc_jar::client::Client, Msg) {
            self.owned_by_none();
            let token = tokens::load(&self.place, &self.socket).unwrap();
            place::connect_owner(&self.place.tokens, &self.socket, WAIT, &token).unwrap()
        }

        /// The jar taken for a tab, as one on the host `far` or here, and the
        /// snapshot it was taken from.
        fn taken(&self, far: Option<&str>) -> (Pane, Option<Snapshot>) {
            let (client, welcome) = self.owner();
            let known = take::KnownOfIt {
                far,
                ..take::KnownOfIt::default()
            };
            let jarred =
                take::take(client, welcome, &self.place, &self.socket, SIZE, known).unwrap();
            let mut host = PtyHost::around_jar(jarred, SIZE).unwrap();
            let snapshot = host.take_adoption().unwrap().snapshot;
            let engine = snapshot.as_ref().map_or_else(
                || PaneEngine::new(SIZE.0, SIZE.1, ROWS),
                |s| snapshots::engine_from(s, SIZE),
            );
            (Pane::adopt(host, engine, Arc::new(|| {})), snapshot)
        }

        /// The tab of a jar on another host, taken with a snapshot of the
        /// first part and nothing more printed: stored by a tab here, whose
        /// schedule sends one however the part's bytes fell.
        fn taken_once_copied(&self, printed: usize) -> Pane {
            let (pane, _) = self.taken(None);
            self.prints(0, printed);
            self.copied_at(printed);
            drops(pane);
            self.taken(FAR).0
        }

        /// The snapshot's binary form becomes one another build made.
        fn copied_by_another_build(&self, offset: usize) {
            let (client, _) = self.owner();
            let (_rx, out) = client.split_queued(WAIT, WAIT).unwrap();
            out.send(&Msg::StoreSnapshot(Snapshot {
                format: SNAPSHOT_BINARY,
                offset: offset as u64,
                rows: SIZE.0,
                cols: SIZE.1,
                blob: b"another build's".to_vec(),
            }))
            .unwrap();
            let unsent = out.close_and_wait(WAIT);
            assert!(unsent.is_empty(), "{unsent}");
        }

        /// The program ends, and its jar with it.
        fn ends(self, mut pane: Pane) {
            pane.shutdown_reporting(super::super::tests::END, || {});
            waited_for("the jar to go", || !self.socket.exists());
        }
    }

    /// The tab has read the first `printed` bytes, counted from `from`.
    fn read_up_to(pane: &Pane, from: usize, printed: usize) {
        let sink = pane.host.snapshot_sink().unwrap();
        waited_for("the tab to read what was printed", || {
            let offsets = (sink.0.offsets.lock()).unwrap_or_else(PoisonError::into_inner);
            offsets.read() == (printed - from) as u64
        });
    }

    /// The connection drops, the program and its jar to run on.
    fn drops(pane: Pane) {
        let host = pane.take_host();
        host.sever_jar();
        std::mem::forget(host);
    }

    /// An engine's whole state, its scrollback too, in the form any build
    /// restores.
    fn whole(engine: &PaneEngine) -> Vec<u8> {
        let binary = engine.encode_snapshot().unwrap();
        PaneEngine::portable_from_binary(&binary, ROWS).unwrap()
    }

    fn whole_of(pane: &Pane) -> Vec<u8> {
        whole(&pane.parser.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Lines in colour, some of which wrap, with wide characters.
    fn lines(from: u32, n: u32) -> Vec<u8> {
        let mut text = String::new();
        for i in from..from + n {
            let (colour, long) = (i % 256, "=".repeat((i % 97) as usize));
            write!(
                text,
                "\x1b[1;38;5;{colour}mline {i}\x1b[0m \x1b[4;48;5;{}m{long}\x1b[m 漢字\r\n",
                255 - colour
            )
            .unwrap();
        }
        text.into_bytes()
    }

    fn far_flags() -> String {
        format!("--ring {} --window {}", far_jar::RING, far_jar::WINDOW)
    }

    /// Taken back from a snapshot older than what was printed since, a tab
    /// shows what it would had it read it all, whichever build made the
    /// snapshot: one of this build after a dropped link, or in a second spyc,
    /// and of another after an upgrade.
    #[test]
    fn a_far_tab_taken_back_has_its_whole_screen_and_scrollback() {
        for (own_build, form) in [(true, SNAPSHOT_BINARY), (false, SNAPSHOT_VT)] {
            let first = lines(0, 3000);
            // Then a cursor kept, marks for pastes, and a full screen.
            let mut then = lines(3000, 200);
            then.extend(b"\x1b7\x1b[?2004h\x1b[?1002h\x1b[?1049h\x1b[2J\x1b[5;20H\x1b[3mfull");
            let last = b"\x1b[7;3H\x1b[0;35mscreen".as_slice();
            let far = Far::new(&built_jar(), &far_flags(), &[&first, &then, last]);
            let (copied, ended) = (first.len(), first.len() + then.len() + last.len());

            let pane = far.taken_once_copied(copied);
            far.prints(1, copied + then.len());
            read_up_to(&pane, copied, copied + then.len());
            drops(pane);
            if !own_build {
                far.copied_by_another_build(copied);
            }
            far.owned_by_none();
            far.prints(2, ended);

            let (pane, from) = far.taken(FAR);
            let from = from.map(|s| (s.format, s.offset));
            assert_eq!(from, Some((form, copied as u64)), "premise: an old one");
            read_up_to(&pane, copied, ended);
            let mut read = PaneEngine::new(SIZE.0, SIZE.1, ROWS);
            read.process(&[&first, then.as_slice(), last].concat());
            assert!(
                whole_of(&pane) == whole(&read),
                "own build's snapshot: {own_build}: taken back:\n{}\nread through:\n{}",
                String::from_utf8_lossy(&whole_of(&pane)),
                String::from_utf8_lossy(&whole(&read))
            );
            far.ends(pane);
        }
    }

    /// The jar of a far tab keeps what was printed since its last snapshot
    /// and, with no spyc there, as much more as any jar keeps.
    #[test]
    fn a_far_jar_keeps_four_mebibytes_printed_with_no_spyc_there() {
        /// What a read of the program's terminal may add.
        const SPARE: usize = 128 << 10;
        // Enough colour that its snapshot holds more than the most a far
        // tab's may be behind.
        let first = lines(0, 12_000);
        let fill =
            |n: usize| -> Vec<u8> { b"behind\r\n".iter().copied().cycle().take(n).collect() };
        let (behind, alone) = (fill((2 << 20) - SPARE), fill((4 << 20) - SPARE));
        let far = Far::new(&built_jar(), &far_flags(), &[&first, &behind, &alone]);
        let copied = first.len();

        let pane = far.taken_once_copied(copied);
        far.prints(1, copied + behind.len());
        read_up_to(&pane, copied, copied + behind.len());
        drops(pane);
        far.owned_by_none();
        far.prints(2, copied + behind.len() + alone.len());

        let (pane, from) = far.taken(FAR);
        assert_eq!(from.map(|s| s.offset), Some(copied as u64), "premise");
        read_up_to(&pane, copied, copied + behind.len() + alone.len());
        let base = far.field("log");
        let base: usize = base.rsplit(' ').next().unwrap().parse().unwrap();
        assert!(base <= copied, "the jar kept from {base}, not {copied}");
        far.ends(pane);
    }

    /// A tab taken back learns how much its jar's log keeps, and from then on
    /// sends no snapshot until enough was printed.
    #[test]
    fn a_far_tab_taken_back_learns_what_its_jars_log_keeps() {
        let first = lines(0, 500);
        let far = Far::new(&built_jar(), &far_flags(), &[&first]);
        let pane = far.taken_once_copied(first.len());
        let sink = pane.host.snapshot_sink().unwrap();
        waited_for("the jar to say what its log keeps", || !sink.wants(0));
        drop(sink);
        far.ends(pane);
    }

    /// A jar that doesn't answer in time what its log keeps, as over a slow
    /// link, is asked again over the tab's own connection, so the tab learns it
    /// all the same (#2860, by the mend of #2711).
    #[test]
    fn a_far_jar_slow_to_say_what_its_log_keeps_is_asked_again() {
        use crate::fork_lock::Fork as _;
        use std::os::unix::fs::PermissionsExt;
        let hold = short_dir();
        let point = hold.path().join("lookup-asked");
        let jar = hold.path().join("pausing-jar");
        let text = format!(
            "#!/bin/sh\nSPYC_JAR_PAUSE=lookup-asked SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
            hold.path().display(),
            built_jar().display()
        );
        crate::fork_lock::write_file(&jar, text).unwrap();
        std::fs::set_permissions(&jar, std::fs::Permissions::from_mode(0o755)).unwrap();
        let first = lines(0, 500);
        let far = Far::new(&jar, &far_flags(), &[&first]);
        let (pane, _) = far.taken(None);
        far.prints(0, first.len());
        far.copied_at(first.len());
        drops(pane);
        far.owned_by_none();
        // Not before: the look at who owns it waits for its answer.
        let made = point.clone();
        take::ONCE_OWNED.at(&far.socket, move || {
            let fifo = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
                .arg(&made)
                .fork_status();
            assert!(fifo.unwrap().success(), "mkfifo");
        });
        let (pane, _) = far.taken(FAR);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(spyc_jar::pause::Gate::open(&point));
        });
        let mut asked = None;
        waited_for("the jar to be asked", || {
            asked = asked.take().or_else(|| rx.try_recv().ok());
            asked.is_some()
        });
        let sink = pane.host.snapshot_sink().unwrap();
        waited_for("the jar to say what its log keeps", || !sink.wants(0));
        drop((sink, asked));
        far.ends(pane);
    }

    /// A jar on another host that an older spyc started, or one a released
    /// `spyc-jar` runs (`SPYC_JAR_OLD_BIN`), keeps no more than it did: a tab
    /// taken back from it has a snapshot stored however little is printed.
    #[test]
    fn a_far_jar_an_older_spyc_started_is_sent_snapshots_as_before() {
        let jar = std::env::var_os("SPYC_JAR_OLD_BIN").map_or_else(built_jar, PathBuf::from);
        let first = lines(0, 500);
        let parts: [&[u8]; 3] = [&first, b"a", b"b"];
        let far = Far::new(&jar, "", &parts);
        let pane = far.taken_once_copied(first.len());
        for i in 1..=2 {
            far.prints(i, first.len() + i);
            far.copied_at(first.len() + i);
        }
        far.ends(pane);
    }
}
