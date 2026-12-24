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
            only_back: false,
            after_quit: None,
            replay_from: None,
            exit_linger: None,
            watch: None,
            info: Vec::new(),
        };
        let ended = super::super::take::back(&spec, &socket, (24, 80)).unwrap();
        assert!(ended.jarred().is_some(), "premise: the jar runs");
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
                only_back: false,
                after_quit: None,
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
                ("owner_pid", "1"),
                ("owner_spyc", this.as_str()),
            ],
        );
        assert_eq!(
            held,
            Some(Holder::Other(Some(1))),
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
    /// before: this spyc's pid on this host is this spyc, any other pid a
    /// process here has another spyc (#2225: one no process has is a spyc
    /// that has gone).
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
        let next = 1;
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

    /// #2225: a jar whose owner's word names a spyc of this host whose pid
    /// no process here has, whatever its instance, is held by a spyc that
    /// has gone: to a take-back (`holder`) and to `^a R`'s ask
    /// (`owned_elsewhere_now`), no other spyc owns it.
    #[test]
    fn a_jar_naming_a_gone_spyc_of_this_host_is_no_other_spycs() {
        use super::super::take::{Holder, owned_elsewhere_now};
        use crate::fork_lock::Fork;
        let mut ended = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        let gone = ended.id();
        let (owner, here) = (gone.to_string(), std::process::id().to_string());
        let _ = ended.wait();
        let (_, host) = pid_and_host();
        let word = format!("{gone}#00000000000000b6@{host}");
        let fields = since_2182(&[
            ("owner", "connected"),
            ("pid", here.as_str()),
            ("owner_pid", owner.as_str()),
            ("owner_spyc", word.as_str()),
        ]);
        assert_eq!(held_by("jg", &fields), Some(Holder::Gone(gone)), "{word}");
        let dir = TestDir::new("jh");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jh");
        let _jar = DescribingJar::at(&socket, &fields);
        assert_eq!(owned_elsewhere_now(&socket, WAIT), None, "{word}");
    }

    /// A killed spyc whose other thread can't end yet keeps its connections
    /// open, so a jar still names it: as its owner, or, a session's own jar,
    /// as its program. It has gone from both.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_spyc_whose_first_thread_has_ended_owns_no_jar_and_runs_in_none() {
        use super::super::take::Holder;
        let mut spyc = crate::proc_group::zombie_tests::FirstThreadEnded::start();
        let gone = spyc.pid;
        let (_, host) = pid_and_host();
        let word = format!("{gone}#00000000000000b6@{host}");
        let (owner, here) = (gone.to_string(), std::process::id().to_string());
        let owned = held_by(
            "jq",
            &since_2182(&[
                ("owner", "connected"),
                ("pid", here.as_str()),
                ("owner_pid", owner.as_str()),
                ("owner_spyc", word.as_str()),
            ]),
        );
        let dir = TestDir::new("jr");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jr");
        let jar = DescribingJar::at(&socket, &[("program_pid", owner.as_str())]);
        let ended = super::super::session::program_ended(&socket);
        drop(jar);
        assert!(
            spyc.runs(),
            "premise: its other thread ran as it was judged"
        );
        assert_eq!(
            (owned, ended),
            (Some(Holder::Gone(gone)), Some(true)),
            "a spyc that has gone still owns its tabs' jars, or runs in its session's"
        );
    }

    /// #2518: an owner that gave no word, by a pid no process here has, may run
    /// on another host: `^a R`'s ask (`owned_elsewhere_now`) finds the jar
    /// another spyc's, so the restart ends nothing there.
    #[test]
    fn an_owner_with_no_word_and_a_pid_not_here_is_another_spyc_to_a_restart() {
        use super::super::take::{OtherSpyc, owned_elsewhere_now};
        let (gone, _) = gone_spyc();
        let pid = gone.to_string();
        let dir = TestDir::new("jw");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jw");
        let fields = since_2182(&[("owner", "connected"), ("owner_pid", pid.as_str())]);
        let _jar = DescribingJar::at(&socket, &fields);
        assert_eq!(
            owned_elsewhere_now(&socket, WAIT),
            Some(OtherSpyc(Some(gone)))
        );
    }

    /// #2410: a host's name names no process table. A jar on another machine
    /// with this host's name, reached through an ssh forward, and a jar here
    /// whose owner reaches it from such a machine, each give an owner's word
    /// with this host's name and a pid no process here has: that spyc may
    /// run where it is, so it is another spyc, to a take-back (`holder`) and
    /// to `^a R`'s ask (`owned_elsewhere_now`), never one that has gone.
    #[test]
    fn an_owner_of_another_table_with_this_hosts_name_is_never_gone() {
        use super::super::take::{Holder, OtherSpyc, owned_elsewhere_now};
        let (gone, word) = gone_spyc();
        let (owner, here) = (gone.to_string(), std::process::id().to_string());
        // The far jar's own pid isn't that of the process listening here; the
        // near one's owner is the forwarding process, whose pid isn't the
        // word's. Pid 1 is neither's.
        for (name, jar_pid, owner_pid) in [
            ("jx", "1", owner.as_str()),
            ("jy", here.as_str(), "1"),
            ("jz", "", owner.as_str()),
        ] {
            let fields = since_2182(&[
                ("pid", jar_pid),
                ("owner", "connected"),
                ("owner_pid", owner_pid),
                ("owner_spyc", word.as_str()),
            ]);
            assert_eq!(
                held_by(name, &fields),
                Some(Holder::Other(Some(gone))),
                "{word}, its jar's pid {jar_pid:?}, its owner's {owner_pid:?}"
            );
            let dir = TestDir::new(name);
            let place = place_in(dir.path());
            place.prepare().unwrap();
            let socket = place.socket(name);
            let _jar = DescribingJar::at(&socket, &fields);
            assert_eq!(
                owned_elsewhere_now(&socket, WAIT),
                Some(OtherSpyc(Some(gone))),
                "{word}, its jar's pid {jar_pid:?}, its owner's {owner_pid:?}"
            );
        }
    }

    /// #2225 with #2380, owner ruling 92: a jar that answers a `-r` picker
    /// naming, as its owner, a spyc of this host that has gone is held by no
    /// spyc as it was asked, as one naming no owner is. The judge counts it
    /// among the jars that answered with no owner, so a pick that finds it
    /// ended since names its program as ended, never as a crash's.
    #[test]
    fn a_jar_naming_a_gone_spyc_answered_the_judge_with_no_owner() {
        use crate::fork_lock::Fork;
        use crate::state::sessions::{Around, Manifest, SavedTab};
        let mut ended = std::process::Command::new("true")
            .fork_spawn()
            .expect("spawn true");
        let gone = ended.id();
        let (owner, here) = (gone.to_string(), std::process::id().to_string());
        let _ = ended.wait();
        let (_, host) = pid_and_host();
        let word = format!("{gone}#00000000000000b6@{host}");
        let fields = since_2182(&[
            ("owner", "connected"),
            ("pid", here.as_str()),
            ("owner_pid", owner.as_str()),
            ("owner_spyc", word.as_str()),
        ]);
        let dir = TestDir::new("jn");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jn");
        let _jar = DescribingJar::at(&socket, &fields);
        let tab: SavedTab = serde_json::from_value(serde_json::json!({
            "command": "sh", "label": "sh", "cwd": "/", "jar_socket": &socket
        }))
        .unwrap();
        let manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", vec![tab]);
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let judged = manifest.judge_in(Around {
            sessions: &sessions,
            own: None,
            saved: None,
            all: &[],
        });
        assert_eq!(judged.taken, None, "premise: no spyc has the session");
        assert!(
            judged.answered.contains(&socket),
            "a jar naming the gone spyc {word} wasn't counted as answering with no \
             owner, so its program, ended before the pick, goes unnamed: {judged:?}"
        );
    }

    /// #2380 with #2225, the refuter's pid reused before the picker: a jar
    /// naming, as its owner, a spyc whose pid another live process now has
    /// holds its session back as on its way to that process. The judge
    /// counts it among the jars it found there (`Judged::asked`), so a pick
    /// that asks again and finds it ended since names its program.
    #[test]
    fn a_jar_naming_a_live_other_process_is_among_the_jars_a_picker_found() {
        use crate::fork_lock::Fork;
        use crate::state::sessions::{Around, Manifest, SavedTab, Taken};
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .fork_spawn()
            .expect("spawn sleep");
        let (_, host) = pid_and_host();
        let word = format!("{}#00000000000000b6@{host}", other.id());
        let fields = since_2182(&[
            ("owner", "connected"),
            ("owner_pid", "1"),
            ("owner_spyc", word.as_str()),
        ]);
        let dir = TestDir::new("jw");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jw");
        let jar = DescribingJar::at(&socket, &fields);
        let tab: SavedTab = serde_json::from_value(serde_json::json!({
            "command": "sh", "label": "sh", "cwd": "/", "jar_socket": &socket
        }))
        .unwrap();
        let manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", vec![tab]);
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let judged = manifest.judge_in(Around {
            sessions: &sessions,
            own: None,
            saved: None,
            all: &[],
        });
        drop(jar);
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(
            judged.taken,
            Some(Taken::JarsHeld),
            "premise: the jar holds the session back: {judged:?}"
        );
        assert!(
            judged.asked(&manifest).contains(&socket),
            "a jar on its way to {word} isn't among the jars the picker found, so its \
             program, ended before the pick, goes unnamed: {judged:?}"
        );
    }

    /// #2380: what a judge says of session 1, saved by `pid`, naming a jar
    /// whose files have gone, one whose lock is free and one still there,
    /// whose owner is `owner` or which never answers. It must have found the
    /// jar still there and neither of the others. `others` are the other
    /// saved sessions, given that jar's socket, and `handing` whether the
    /// session's handover lock is held.
    fn judged_with_one_jar_there(
        name: &str,
        pid: Option<u32>,
        owner: Option<&str>,
        others: impl Fn(&Path) -> Vec<crate::state::sessions::Manifest>,
        handing: bool,
    ) -> crate::state::sessions::Judged {
        use crate::state::sessions::{Around, Manifest};
        let dir = TestDir::new(name);
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let [there, free, missing] = [name, "free", "gone"].map(|n| place.socket(n));
        spyc_jar::dead_socket::dead_socket(&free);
        std::fs::write(spyc_jar::lock::path(&free), "").unwrap();
        let here = std::process::id().to_string();
        let fields = owner.map(|word| {
            since_2182(&[
                ("owner", "connected"),
                ("pid", here.as_str()),
                ("owner_pid", word.split('#').next().unwrap_or_default()),
                ("owner_spyc", word),
            ])
        });
        let _answers = fields.map(|fields| DescribingJar::at(&there, &fields));
        let _silent = owner.is_none().then(|| UnixListener::bind(&there).unwrap());
        let tabs = [&missing, &free, &there].map(|s| naming(s)).to_vec();
        let mut manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", tabs);
        manifest.pid = pid;
        let [sessions, saved] = ["sessions", "saved"].map(|d| dir.path().join(d));
        std::fs::create_dir(&sessions).unwrap();
        std::fs::create_dir(&saved).unwrap();
        let _handing = handing.then(|| {
            let lock = std::fs::File::create(crate::state::handover_lock::path(&saved, 1)).unwrap();
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
            lock
        });
        let judged = manifest.judge_in(Around {
            sessions: &sessions,
            own: None,
            saved: Some(&saved),
            all: &others(&there),
        });
        assert_eq!(
            judged.asked(&manifest),
            std::iter::once(there).collect(),
            "the judge found another jar than the one still there: {judged:?}"
        );
        judged
    }

    /// A saved tab naming the jar at `socket`.
    fn naming(socket: &Path) -> crate::state::sessions::SavedTab {
        serde_json::from_value(serde_json::json!({
            "command": "sh", "label": "sh", "cwd": "/", "jar_socket": socket
        }))
        .unwrap()
    }

    /// A process that runs until it is dropped, a spyc to the judge.
    struct Runs(std::process::Child);

    impl Runs {
        fn new() -> Self {
            use crate::fork_lock::Fork;
            let sleep = std::process::Command::new("sleep").arg("60").fork_spawn();
            Self(sleep.expect("spawn sleep"))
        }

        /// It as a jar's owner names itself.
        fn word(&self) -> String {
            format!("{}#00000000000000b6@{}", self.0.id(), pid_and_host().1)
        }
    }

    impl Drop for Runs {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The pid and the word of a spyc that has gone.
    fn gone_spyc() -> (u32, String) {
        let ended = Runs::new();
        (ended.0.id(), ended.word())
    }

    /// A jar that gives its owner's pid and no word, a pid no process here
    /// has: its spyc died before the jar read its word, or runs on another
    /// host. The judge concludes neither: the session is no other spyc's, so
    /// no copy starts its agents again, and the jar is left out of a restore,
    /// its program not started here. It is asked again like one that didn't
    /// answer.
    #[test]
    fn a_jar_whose_dead_owner_gave_no_word_is_left_alone_never_anothers() {
        use crate::state::sessions::{Around, Manifest};
        let (gone, _) = gone_spyc();
        let pid = gone.to_string();
        let dir = TestDir::new("jo");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jo");
        let fields = since_2182(&[("owner", "connected"), ("owner_pid", pid.as_str())]);
        let _jar = DescribingJar::at(&socket, &fields);
        let manifest = Manifest::one_project(1, 0, "SAGE", "/work/alpha", vec![naming(&socket)]);
        let sessions = dir.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let judged = manifest.judge_in(Around {
            sessions: &sessions,
            own: None,
            saved: None,
            all: &[],
        });
        assert_eq!(judged.taken, None, "another spyc's by a pid no process has");
        assert_eq!(
            judged.left_out(),
            std::iter::once(socket.clone()).collect(),
            "a jar that may run its program was not left alone: {judged:?}"
        );
        assert!(crate::pane::jar::may_answer_later(&socket), "asked again");
    }

    /// #2380: no spyc has the session, and its jar answers naming a gone one.
    #[test]
    fn a_verdict_no_spyc_holds_found_only_the_jar_still_there() {
        let (pid, word) = gone_spyc();
        let judged = judged_with_one_jar_there("ja", Some(pid), Some(&word), |_| vec![], false);
        assert_eq!((judged.taken, judged.answered.len()), (None, 1), "premise");
    }

    /// #2380: its jar takes a connection and never answers.
    #[test]
    fn a_verdict_of_a_silent_jar_found_only_the_jar_still_there() {
        let (pid, _) = gone_spyc();
        let judged = judged_with_one_jar_there("jb", Some(pid), None, |_| vec![], false);
        assert_eq!(
            (judged.taken, judged.unanswered.len()),
            (None, 1),
            "premise"
        );
    }

    /// #2380: saved as no running spyc's, its jar on its way to another
    /// process: held by it. Saved by a spyc that has gone, whose pid that
    /// process has now, no spyc has the session, and the jar is found all
    /// the same.
    #[test]
    fn a_verdict_of_a_jar_on_its_way_found_only_the_jar_still_there() {
        use crate::state::sessions::Taken;
        let other = Runs::new();
        let judged = judged_with_one_jar_there("jc", None, Some(&other.word()), |_| vec![], false);
        assert_eq!(judged.taken, Some(Taken::JarsHeld), "premise");
        let (pid, _) = gone_spyc();
        let judged =
            judged_with_one_jar_there("jd", Some(pid), Some(&other.word()), |_| vec![], false);
        assert_eq!(
            (judged.taken, judged.on_its_way.len()),
            (None, 1),
            "premise"
        );
    }

    /// #2380: its jar is a running spyc's, whose saved session names it.
    #[test]
    fn a_verdict_of_a_jar_a_running_spyc_has_found_only_the_jar_still_there() {
        use crate::state::sessions::Manifest;
        let (pid, _) = gone_spyc();
        let other = Runs::new();
        let has = |jar: &Path| {
            let mut m = Manifest::one_project(2, 0, "CLOVE", "/work/beta", vec![naming(jar)]);
            m.pid = Some(other.0.id());
            vec![m]
        };
        let judged = judged_with_one_jar_there("je", Some(pid), Some(&other.word()), has, false);
        assert_eq!((judged.taken, judged.held.len()), (None, 1), "premise");
    }

    /// #2226: a jar another spyc owns, that spyc's session saved only after the
    /// picker read the saved ones. Asked again, they are read again, and the
    /// jar is that spyc's: not one on its way, waited for until the asking
    /// runs out.
    #[test]
    fn a_session_saved_since_the_first_asking_says_whose_the_jar_is() {
        use crate::state::sessions::{Around, Manifest};
        let dir = TestDir::new("jg");
        let place = place_in(dir.path());
        place.prepare().unwrap();
        let socket = place.socket("jg");
        let other = Runs::new();
        let (here, owner) = (std::process::id().to_string(), other.0.id().to_string());
        let word = other.word();
        let fields = since_2182(&[
            ("owner", "connected"),
            ("pid", here.as_str()),
            ("owner_pid", owner.as_str()),
            ("owner_spyc", word.as_str()),
        ]);
        let _jar = DescribingJar::at(&socket, &fields);
        let [sessions, saved] = ["sessions", "saved"].map(|d| dir.path().join(d));
        std::fs::create_dir(&sessions).unwrap();
        std::fs::create_dir(&saved).unwrap();
        let mut manifest =
            Manifest::one_project(1, 0, "SAGE", "/work/alpha", vec![naming(&socket)]);
        manifest.pid = Some(gone_spyc().0);
        let mut theirs = Manifest::one_project(2, 0, "CLOVE", "/work/beta", vec![naming(&socket)]);
        theirs.pid = Some(other.0.id());
        std::fs::write(
            saved.join("2.json"),
            serde_json::to_string(&theirs).unwrap(),
        )
        .unwrap();
        let around = Around {
            sessions: &sessions,
            own: None,
            saved: Some(&saved),
            // As the picker read them, before that spyc saved its own.
            all: &[],
        };
        assert_eq!(
            manifest.judge_in(around).on_its_way.len(),
            1,
            "premise: by the sessions the picker read, the jar is on its way"
        );
        let judged = manifest.judge_asking_again(around);
        assert_eq!(
            (judged.held, judged.on_its_way.len()),
            (std::iter::once(socket).collect(), 0),
            "(the jars a saved session says another spyc has, those on their way)"
        );
    }

    /// #2380: the spyc that saved it holds its handover lock.
    #[test]
    fn a_verdict_of_a_session_being_handed_over_found_only_the_jar_still_there() {
        use crate::state::sessions::Taken;
        let (_, word) = gone_spyc();
        let judged = judged_with_one_jar_there("jf", None, Some(&word), |_| vec![], true);
        assert_eq!(judged.taken, Some(Taken::HandingOver), "premise");
    }
}
