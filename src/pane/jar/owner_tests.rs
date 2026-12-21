//! A jar that says it has an owner but names no pid for it: what a jar says
//! for a moment as an owner it took leaves. A retake asks the jar again, and
//! `^a R`'s check of who owns the jar names no other spyc on it (the flake in
//! `a_tab_whose_jar_is_silent_past_one_welcome_is_taken_back_once_it_answers`).

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use spyc_jar::proto::{self, Msg, Role};

    use super::super::place::{HOLD, Place};
    use super::super::test_dir::TestDir;

    /// How long the fake jar waits for a client's next frame.
    const WAIT: Duration = Duration::from_secs(5);

    /// A place in `dir` whose jars this test never starts.
    fn place_in(dir: &Path) -> Place {
        Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: HOLD,
            repaint_hold: Duration::from_secs(2),
        }
    }

    /// A jar with an owner it can't name, which is what a jar says for a moment
    /// as an owner it took leaves (its connection gone from its table, its owner
    /// not yet cleared). It refuses its first owner's hello as taken, describes
    /// that owner to a lookup as connected with no pid, and refuses each later
    /// owner's hello for another reason, so what a client did next shows. It
    /// counts the owners' hellos.
    struct UnnamedOwnerJar {
        socket: PathBuf,
        hellos: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl UnnamedOwnerJar {
        fn at(socket: &Path) -> Self {
            Self::saying(socket, "connected", false)
        }

        /// A jar that describes its owner as `owner` with no pid, and refuses
        /// every owner's hello as taken when `always_taken`, the first only
        /// otherwise.
        fn saying(socket: &Path, owner: &'static str, always_taken: bool) -> Self {
            use std::sync::atomic::Ordering::SeqCst;
            let listener = UnixListener::bind(socket).unwrap();
            let hellos = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (counted, stopped) = (hellos.clone(), stop.clone());
            let thread = std::thread::spawn(move || {
                for conn in listener.incoming() {
                    if stopped.load(SeqCst) {
                        break;
                    }
                    let Ok(mut conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(WAIT));
                    // A connection that only asks whether the jar answers sends
                    // nothing.
                    let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                        continue;
                    };
                    let reply = if role == Role::Owner {
                        if counted.fetch_add(1, SeqCst) == 0 || always_taken {
                            Msg::Refused {
                                reason: proto::reason::OWNER_PRESENT,
                                why: "the jar already has an owner".into(),
                            }
                        } else {
                            Msg::Refused {
                                reason: proto::reason::ROLE_NOT_PERMITTED,
                                why: "asked again".into(),
                            }
                        }
                    } else {
                        let welcome = Msg::Welcome {
                            version: proto::VERSION,
                            child_pid: 0,
                            head: 0,
                            base: 0,
                            rows: 24,
                            cols: 80,
                        };
                        if proto::write_msg(&mut conn, &welcome).is_err()
                            || !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe)))
                        {
                            continue;
                        }
                        Msg::Description {
                            fields: vec![
                                ("owner".into(), owner.into()),
                                ("owner_pid".into(), String::new()),
                            ],
                        }
                    };
                    let _ = proto::write_msg(&mut conn, &reply);
                }
            });
            Self {
                socket: socket.to_path_buf(),
                hellos,
                stop,
                thread: Some(thread),
            }
        }

        fn owner_hellos(&self) -> usize {
            self.hellos.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for UnnamedOwnerJar {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = UnixStream::connect(&self.socket);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// A retake whose jar says it has an owner it can't name asks the jar again:
    /// a pid the jar didn't give names no other spyc. (The flake in
    /// `a_tab_whose_jar_is_silent_past_one_welcome_is_taken_back_once_it_answers`:
    /// after the jar is continued, the hello the retake's first try left behind
    /// can be taken as its owner and let go, and a description between the two
    /// names no pid.)
    #[test]
    fn a_retake_asks_again_when_its_jar_names_no_owner() {
        let dir = TestDir::new("jo");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("dddd");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let jar = UnnamedOwnerJar::at(&socket);
        let spec = super::super::Spec {
            place,
            name: "dddd".into(),
            adopt: Some(socket.clone()),
            adopt_process: None,
            retake: true,
            replay_from: None,
            exit_linger: None,
            watch: None,
            info: Vec::new(),
        };
        let ended = super::super::take::back(&spec, &socket, (24, 80)).unwrap();
        assert!(ended.is_some(), "premise: the jar runs");
        assert_eq!(
            jar.owner_hellos(),
            2,
            "the retake took an owner the jar can't name for another spyc's, and stopped asking"
        );
    }

    /// #1399: a retake whose jar refuses it as taken while naming no owner, or
    /// an owner with no pid, asks again at most once a `LET_GO_POLL` (100 ms),
    /// never in a tight loop for as long as the tab is open. The jar counts the
    /// asks; the count is read before the time, and a pause between asks makes
    /// the Nth come at least (N - 1) pauses in, however loaded the machine.
    #[test]
    fn a_retake_asks_a_jar_naming_no_owner_pid_at_a_bounded_pace() {
        const PAUSE: Duration = Duration::from_millis(100);
        const ASKS: usize = 6;
        for owner in ["connected", "none"] {
            let dir = TestDir::new("jo");
            let place = place_in(dir.path());
            place.prepare().unwrap();
            let socket = place.socket("ffff");
            super::super::tokens::save(&place, &socket, b"t").unwrap();
            let jar = UnnamedOwnerJar::saying(&socket, owner, true);
            let (stand_in, watch) = super::super::starting_watched("", None, (24, 80));
            let spec = super::super::Spec {
                place,
                name: "ffff".into(),
                adopt: Some(socket.clone()),
                adopt_process: None,
                retake: true,
                replay_from: None,
                exit_linger: None,
                watch: Some(watch),
                info: Vec::new(),
            };
            // These two readings measure a rate: the bound below comes from the
            // time that really passed, and load only lowers the asks per time
            // passed, so no clock decides a fact here (`deadline_guard` pin).
            let started = std::time::Instant::now();
            let retake = std::thread::spawn(move || {
                let _ = super::super::take::back(&spec, &socket, (24, 80));
            });
            let mut patience = crate::patience::Patience::new(format!(
                "owner {owner}: the retake to ask {ASKS} times"
            ));
            let (asked, took) = loop {
                let asked = jar.owner_hellos();
                let took = started.elapsed();
                if asked >= ASKS {
                    break (asked, took);
                }
                patience.tick(|| format!("it asked {asked} times"));
                std::thread::sleep(Duration::from_millis(5));
            };
            drop(stand_in);
            retake.join().expect("the retake ends with its tab");
            let most = took.as_nanos() / PAUSE.as_nanos() + 1;
            assert!(
                asked as u128 <= most,
                "owner {owner}: asked {asked} times in {took:?}, more than once a {PAUSE:?}"
            );
        }
    }

    /// `^a R` asks the jar who owns it: an owner the jar can't name is no other
    /// spyc's, so the restart isn't refused on it.
    #[test]
    fn a_jar_that_names_no_owner_is_not_another_spycs() {
        let dir = TestDir::new("jo");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("eeee");
        let _jar = UnnamedOwnerJar::at(&socket);
        assert_eq!(
            super::super::take::owned_elsewhere_now(&socket, WAIT),
            None,
            "an owner the jar can't name was taken for another spyc's"
        );
    }

    /// A jar that answers each lookup's `describe` with `fields`, and
    /// refuses every other role.
    struct DescribingJar {
        socket: PathBuf,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl DescribingJar {
        fn at(socket: &Path, fields: &[(&str, &str)]) -> Self {
            use std::sync::atomic::Ordering::SeqCst;
            let fields: Vec<(String, String)> = fields
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            let listener = UnixListener::bind(socket).unwrap();
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stopped = stop.clone();
            let thread = std::thread::spawn(move || {
                for conn in listener.incoming() {
                    if stopped.load(SeqCst) {
                        break;
                    }
                    let Ok(mut conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(WAIT));
                    let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                        continue;
                    };
                    if role != Role::Lookup {
                        let refused = Msg::Refused {
                            reason: proto::reason::ROLE_NOT_PERMITTED,
                            why: "a lookup only".into(),
                        };
                        let _ = proto::write_msg(&mut conn, &refused);
                        continue;
                    }
                    let welcome = Msg::Welcome {
                        version: proto::VERSION,
                        child_pid: 0,
                        head: 0,
                        base: 0,
                        rows: 24,
                        cols: 80,
                    };
                    if proto::write_msg(&mut conn, &welcome).is_err()
                        || !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe)))
                    {
                        continue;
                    }
                    let described = Msg::Description {
                        fields: fields.clone(),
                    };
                    let _ = proto::write_msg(&mut conn, &described);
                }
            });
            Self {
                socket: socket.to_path_buf(),
                stop,
                thread: Some(thread),
            }
        }
    }

    impl Drop for DescribingJar {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = UnixStream::connect(&self.socket);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// This spyc as it names itself to a jar.
    fn this_spyc() -> String {
        super::super::take::own_spyc().to_string()
    }

    /// This process's pid, and its host as `uname` names it.
    fn pid_and_host() -> (u32, String) {
        let host = rustix::system::uname();
        (
            std::process::id(),
            host.nodename().to_string_lossy().trim().to_owned(),
        )
    }

    /// `fields` and the keys a jar describes itself by since #2182, empty.
    fn since_2182<'a>(fields: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let keys = [
            "program_cwd",
            "foreground_pid",
            "foreground_command",
            "foreground_cwd",
        ];
        fields
            .iter()
            .copied()
            .chain(keys.into_iter().map(|k| (k, "")))
            .collect()
    }

    /// Who owns a jar that describes its owner by `fields`.
    fn held_by(name: &str, fields: &[(&str, &str)]) -> Option<super::super::take::Holder> {
        let dir = TestDir::new(name);
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket(name);
        let _jar = DescribingJar::at(&socket, fields);
        super::super::take::holder(&socket)
    }

    /// #2182: over an ssh forward a jar's peer is sshd, so the pid the jar
    /// gives for its owner (`owner_pid`) names no spyc. The owner's own
    /// word (`owner_spyc`) says which spyc owns the jar: this
    /// one, whatever pid the jar gives, and another one, even when the jar
    /// gives this spyc's pid.
    #[test]
    fn a_jar_is_held_by_the_spyc_its_owner_names_whatever_its_pid() {
        use super::super::take::Holder;
        let mine = std::process::id().to_string();
        let this = this_spyc();
        let elsewhere = format!("{mine}@another-host");
        let held = held_by(
            "jm",
            &since_2182(&[
                ("owner", "connected"),
                ("owner_pid", "1"),
                ("owner_spyc", this.as_str()),
            ]),
        );
        assert_eq!(held, Some(Holder::This), "this spyc, by its own word");
        let held = held_by(
            "jn",
            &since_2182(&[
                ("owner", "connected"),
                ("owner_pid", mine.as_str()),
                ("owner_spyc", elsewhere.as_str()),
            ]),
        );
        assert!(
            matches!(held, Some(Holder::Other(_))),
            "a spyc on another host, whatever pid the jar gives: {held:?}"
        );
        let held = held_by(
            "jo",
            &[("owner", "connected"), ("owner_pid", mine.as_str())],
        );
        assert_eq!(
            held,
            Some(Holder::This),
            "an owner that named no spyc is known by its pid, as before"
        );
    }

    /// #2182: a spyc names itself to each jar it takes (`owner_spyc`),
    /// right after it asks for the log.
    #[test]
    fn a_spyc_names_itself_to_each_jar_it_takes() {
        let (jar, _host) = super::super::fake::host_in_fake_jar(std::process::id());
        assert_eq!(jar.named(), this_spyc());
    }

    /// #2182: a spyc names itself to its jars as it is when it first does,
    /// `PID#INSTANCE@HOST`, and knows that word for its own after its host is
    /// renamed (macOS renames a host with no `HostName` set when it joins
    /// another network), so its own jar is never taken for another host's.
    #[test]
    fn a_spyc_knows_its_own_word_after_its_host_is_renamed() {
        use super::super::take::{Holder, RENAMED, own_spyc};
        let word = own_spyc().to_string();
        RENAMED.with(|r| *r.borrow_mut() = Some("a-renamed-host".into()));
        let held = held_by(
            "jr",
            &since_2182(&[
                ("owner", "connected"),
                ("owner_pid", "1"),
                ("owner_spyc", word.as_str()),
            ]),
        );
        RENAMED.with(|r| *r.borrow_mut() = None);
        assert_eq!(
            held,
            Some(Holder::This),
            "its own word, {word}, after a rename"
        );
    }

    /// #2182: a jar from before #2182 keeps `owner_spyc` once its owner
    /// has gone, so a word this spyc left there can outlive its connection
    /// while an owner that names no spyc (an older spyc, `spyc-jar attach`)
    /// holds the jar. A jar that doesn't describe itself by #2182's keys is
    /// known by its owner's pid alone.
    #[test]
    fn an_older_jars_owner_is_known_by_its_pid_alone() {
        use super::super::take::Holder;
        let this = this_spyc();
        let held = held_by(
            "jp",
            &[
                ("owner", "connected"),
                ("owner_pid", "4242"),
                ("owner_spyc", this.as_str()),
            ],
        );
        assert_eq!(
            held,
            Some(Holder::Other(Some(4242))),
            "an older jar's word of a gone owner, under another"
        );
    }

    /// Owner ruling 77 (B6): a spyc names itself to a jar as
    /// `PID#INSTANCE@HOST`, its pid in decimal and its instance in hex, so
    /// two spycs with one pid on one host (two pid namespaces under one
    /// host's name) are two owners. A word that names this spyc's pid and
    /// host but another instance is another spyc's, to a take-back
    /// (`holder`) and to `^a R`'s ask (`owned_elsewhere_now`), whatever pid
    /// the jar gives; this spyc's own word is this spyc's.
    #[test]
    fn a_spyc_with_this_pid_and_host_but_another_instance_is_another_owner() {
        use super::super::take::{Holder, OtherSpyc, owned_elsewhere_now};
        let (pid, host) = pid_and_host();
        let mine = pid.to_string();
        // An instance spyc draws at random matches this one once in 2^64.
        let other = format!("{pid}#00000000000000b6@{host}");
        let fields = since_2182(&[
            ("owner", "connected"),
            ("owner_pid", mine.as_str()),
            ("owner_spyc", other.as_str()),
        ]);
        assert_eq!(
            held_by("ji", &fields),
            Some(Holder::Other(Some(pid))),
            "this pid and host, another instance: {other}"
        );
        let dir = TestDir::new("jk");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jk");
        let jar = DescribingJar::at(&socket, &fields);
        assert_eq!(
            owned_elsewhere_now(&socket, WAIT),
            Some(OtherSpyc(Some(pid))),
            "`^a R`'s ask, this pid and host, another instance: {other}"
        );
        drop(jar);
        let word = this_spyc();
        let named = word
            .split_once('@')
            .and_then(|(named, h)| Some((named.split_once('#')?, h)));
        assert!(
            named.is_some_and(|((p, instance), h)| p == mine
                && h == host
                && instance.len() == 16
                && u64::from_str_radix(instance, 16).is_ok()),
            "this spyc names itself `PID#INSTANCE@HOST`: {word:?}"
        );
        let fields = since_2182(&[
            ("owner", "connected"),
            ("owner_pid", "1"),
            ("owner_spyc", word.as_str()),
        ]);
        assert_eq!(held_by("jl", &fields), Some(Holder::This), "{word}");
        let socket = place.socket("jm");
        let _jar = DescribingJar::at(&socket, &fields);
        assert_eq!(owned_elsewhere_now(&socket, WAIT), None, "{word}");
    }

    /// Owner ruling 77 (B6): a spyc from before the ruling named itself to a
    /// jar `PID@HOST`, no instance, and an `:upgrade` in place from such a
    /// build leaves that word on a jar until the jar sees the earlier
    /// image's connection gone. Such a word is known by its pid and host, as
    /// before: this spyc's pid on this host is this spyc, any other pid
    /// another spyc.
    #[test]
    fn a_word_from_before_the_instance_is_known_by_its_pid_and_host() {
        use super::super::take::Holder;
        let (pid, host) = pid_and_host();
        let old = format!("{pid}@{host}");
        let held = held_by(
            "jq",
            &since_2182(&[
                ("owner", "connected"),
                ("owner_pid", "1"),
                ("owner_spyc", old.as_str()),
            ]),
        );
        assert_eq!(held, Some(Holder::This), "{old}");
        let next = pid.wrapping_add(1);
        let another = format!("{next}@{host}");
        let held = held_by(
            "js",
            &since_2182(&[
                ("owner", "connected"),
                ("owner_pid", "1"),
                ("owner_spyc", another.as_str()),
            ]),
        );
        assert_eq!(held, Some(Holder::Other(Some(next))), "{another}");
    }

    /// The pid of a spyc this one took a session from, in the B6 probe
    /// below: above macOS's pid limit, so never the test's own, and named
    /// by no other test, since `took_over_from` lasts for the process.
    const PREDECESSOR: u32 = 4_190_001;

    /// The instance of the spyc `PREDECESSOR`: not the `…b6` the B6 probe's
    /// other spyc names itself by.
    const PREDECESSORS_INSTANCE: u64 = 0x0000_0000_0000_00a6;

    /// This spyc took a session from the spyc `PREDECESSOR`, as that spyc
    /// handed it over, naming its instance (owner ruling 88).
    fn took_over_from_the_predecessor() {
        super::super::take::took_over_from(PREDECESSOR, Some(PREDECESSORS_INSTANCE));
    }

    /// A jar a spyc owns, by its word `word`, until it lets go for a moment
    /// (as an `:upgrade` in place does, its `exec` closing its connection):
    /// from the third lookup on, the jar names no owner and takes the next
    /// owner that asks. Each owner refused as taken, each one taken, and
    /// each signal a taker sends, is counted.
    struct HeldByJar {
        socket: PathBuf,
        refused: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        taken: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        signals: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl HeldByJar {
        fn at(socket: &Path, word: &str) -> Self {
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
            let word = word.to_string();
            let listener = UnixListener::bind(socket).unwrap();
            let counter = || Arc::new(AtomicUsize::new(0));
            let (refused, taken, signals, lookups) = (counter(), counter(), counter(), counter());
            let stop = Arc::new(AtomicBool::new(false));
            let (r, t, g, stopped) = (
                refused.clone(),
                taken.clone(),
                signals.clone(),
                stop.clone(),
            );
            let thread = std::thread::spawn(move || {
                for conn in listener.incoming() {
                    if stopped.load(SeqCst) {
                        break;
                    }
                    let Ok(mut conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(WAIT));
                    let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                        continue;
                    };
                    let held = lookups.load(SeqCst) < 3;
                    let welcome = Msg::Welcome {
                        version: proto::VERSION,
                        child_pid: 0,
                        head: 0,
                        base: 0,
                        rows: 24,
                        cols: 80,
                    };
                    if role == Role::Owner {
                        if held {
                            r.fetch_add(1, SeqCst);
                            let refused = Msg::Refused {
                                reason: proto::reason::OWNER_PRESENT,
                                why: "the jar already has an owner".into(),
                            };
                            let _ = proto::write_msg(&mut conn, &refused);
                            continue;
                        }
                        t.fetch_add(1, SeqCst);
                        if proto::write_msg(&mut conn, &welcome).is_err() {
                            continue;
                        }
                        if let Ok(Some(Msg::Signal { .. })) = proto::read_msg(&mut conn) {
                            g.fetch_add(1, SeqCst);
                        }
                        continue;
                    }
                    lookups.fetch_add(1, SeqCst);
                    if proto::write_msg(&mut conn, &welcome).is_err()
                        || !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Describe)))
                    {
                        continue;
                    }
                    let fields = since_2182(&[
                        ("owner", if held { "connected" } else { "none" }),
                        ("owner_pid", "1"),
                        ("owner_spyc", if held { word.as_str() } else { "" }),
                    ])
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                    let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
                }
            });
            Self {
                socket: socket.to_path_buf(),
                refused,
                taken,
                signals,
                stop,
                thread: Some(thread),
            }
        }

        fn count(of: &std::sync::atomic::AtomicUsize) -> usize {
            of.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drop for HeldByJar {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = UnixStream::connect(&self.socket);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Owner ruling 83 (B6 probe): this spyc took a session from the spyc
    /// with pid `PREDECESSOR`. A jar whose owner's word names that pid and
    /// this host but another instance is another spyc's (owner ruling 77:
    /// one pid on one host's name is two spycs by their instance), to a
    /// take-back (`holder`) and to a judge of a saved session (`owned`),
    /// never the predecessor's.
    #[test]
    fn b6_a_predecessors_pid_with_another_instance_is_another_spyc() {
        use super::super::take::{Holder, Owned};
        let (_, host) = pid_and_host();
        assert_ne!(PREDECESSOR, std::process::id(), "premise");
        took_over_from_the_predecessor();
        let other = format!("{PREDECESSOR}#00000000000000b6@{host}");
        let fields = since_2182(&[
            ("owner", "connected"),
            ("owner_pid", "1"),
            ("owner_spyc", other.as_str()),
        ]);
        let take_back = held_by("jb6", &fields);
        let dir = TestDir::new("jb6o");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jb6o");
        let _jar = DescribingJar::at(&socket, &fields);
        assert_eq!(
            (take_back, super::super::owned(&socket)),
            (
                Some(Holder::Other(Some(PREDECESSOR))),
                Owned::ByAnother(Some(PREDECESSOR))
            ),
            "(a take-back, a saved session's judge) for the predecessor's pid and host, \
             another instance: {other}"
        );
    }

    /// Owner ruling 83 (B6 probe), run: `^a R` on a tab whose jar another
    /// live spyc owns, by the predecessor's pid and host but another
    /// instance, is refused at once (`OwnedElsewhere`) and sends no signal,
    /// as for any other spyc's jar: it never waits for that spyc to let go
    /// and then ends its program.
    #[test]
    fn b6_a_restart_never_ends_the_program_of_a_spyc_with_the_predecessors_pid() {
        use super::super::take::OwnedElsewhere;
        let (_, host) = pid_and_host();
        took_over_from_the_predecessor();
        let other = format!("{PREDECESSOR}#00000000000000b6@{host}");
        let dir = TestDir::new("jb6e");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jb6e");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let jar = HeldByJar::at(&socket, &other);
        let ended = super::super::end_held(&place, &socket, None, None, None);
        let counts = (
            HeldByJar::count(&jar.refused),
            HeldByJar::count(&jar.taken),
            HeldByJar::count(&jar.signals),
        );
        assert_eq!(
            counts,
            (1, 0, 0),
            "(owners refused, taken, signals sent) for {other}: {ended:?}"
        );
        assert!(
            ended
                .as_ref()
                .is_err_and(|e| e.downcast_ref::<OwnedElsewhere>().is_some()),
            "the restart wasn't refused as another spyc's: {ended:?}"
        );
    }

    /// Owner ruling 83 (B6 probe), run: a retake of a tab whose jar another
    /// live spyc owns, by the predecessor's pid and host but another
    /// instance, leaves the tab detached at once, never waiting for that
    /// spyc to let go and then taking the jar's lease from it.
    #[test]
    fn b6_a_retake_never_takes_the_lease_of_a_spyc_with_the_predecessors_pid() {
        let (_, host) = pid_and_host();
        took_over_from_the_predecessor();
        let other = format!("{PREDECESSOR}#00000000000000b6@{host}");
        let dir = TestDir::new("jb6r");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jb6r");
        super::super::tokens::save(&place, &socket, b"t").unwrap();
        let jar = HeldByJar::at(&socket, &other);
        let (stand_in, watch) = super::super::starting_watched("", None, (24, 80));
        let spec = super::super::Spec {
            place,
            name: "jb6r".into(),
            adopt: Some(socket.clone()),
            adopt_process: None,
            retake: true,
            replay_from: None,
            exit_linger: None,
            watch: Some(watch),
            info: Vec::new(),
        };
        let retake = std::thread::spawn(move || {
            let _ = super::super::take::back(&spec, &socket, (24, 80));
        });
        let mut patience =
            crate::patience::Patience::new("the retake to leave its tab or take the jar");
        while !retake.is_finished() && HeldByJar::count(&jar.taken) == 0 {
            patience.tick(|| format!("refused {}", HeldByJar::count(&jar.refused)));
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(stand_in);
        retake.join().expect("the retake ends with its tab");
        assert_eq!(
            (HeldByJar::count(&jar.refused), HeldByJar::count(&jar.taken)),
            (1, 0),
            "(owners refused, taken) for {other}: the retake waited and took the lease"
        );
    }
}
