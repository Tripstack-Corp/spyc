//! What a tab's start does with the token its socket's name keeps (#2512): a
//! start that is refused, or whose jar never runs, leaves the token it found
//! there, and one that wins has its own in place before its jar runs.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::super::place::{Place, SocketState, socket_state};
    use super::super::test_dir::built_jar;
    use super::super::tests::{END, place_in, short_dir};
    use super::super::{Spec, tokens};
    use crate::pane::earlier::{Earlier, Forget};
    use crate::pane::pty_host::{PtyHost, PtySpec};

    const NAME: &str = "0123456789abcdef";

    /// Start the tab [`NAME`] in `place`, or take back the jar at `adopt`, in
    /// the place of the program `earlier`.
    fn start(place: &Place, adopt: Option<PathBuf>, earlier: Earlier) -> anyhow::Result<PtyHost> {
        PtyHost::spawn(PtySpec {
            project_env: &[],
            shell: None,
            command: "exec cat",
            rows: 24,
            cols: 80,
            cwd: place.tokens.parent().expect("a test's directory"),
            env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: Some(Spec {
                place: place.clone(),
                name: NAME.into(),
                adopt,
                adopt_process: None,
                retake: false,
                only_back: false,
                after_quit: None,
                replay_from: None,
                exit_linger: None,
                watch: None,
                info: Vec::new(),
            }),
            record: None,
            record_process: None,
            earlier,
            forget: Forget::default(),
            keep_unfinished: false,
        })
    }

    /// Leave the jar of `host` and its program running, as a crash of spyc
    /// does.
    fn crash(host: PtyHost) {
        host.sever_jar();
        std::mem::forget(host);
    }

    /// Take the jar at `place`'s socket back with the token kept for it.
    fn taken_back(place: &Place) -> Result<PtyHost, String> {
        let host =
            start(place, Some(place.socket(NAME)), Earlier::None).map_err(|e| format!("{e:#}"))?;
        if host.adopted() {
            Ok(host)
        } else {
            Err("the tab was left without its program".into())
        }
    }

    /// Where the token of the tab's jar is kept: by its socket's name.
    fn token_path(place: &Place) -> PathBuf {
        place.tokens.join(place.socket(NAME).file_stem().unwrap())
    }

    fn owner_path(place: &Place) -> PathBuf {
        let owners = place.tokens.with_file_name("jar-token-owners");
        owners.join(token_path(place).file_name().unwrap())
    }

    /// The token kept for the tab and its owner record, each with its file's
    /// inode, which a file written anew changes.
    fn kept(place: &Place) -> [Option<(String, u64)>; 2] {
        [token_path(place), owner_path(place)].map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some((text, path.metadata().ok()?.ino()))
        })
    }

    /// A `spyc-jar` in `dir` that is `script`.
    fn scripted_jar(dir: &Path, name: &str, script: &str) -> PathBuf {
        let path = dir.join(name);
        crate::fork_lock::write_file(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The socket and lock file of a running jar, out of the way until this
    /// is dropped, as a logout's cleanup takes them and the jar puts them
    /// back.
    struct FilesGone(Vec<(PathBuf, PathBuf)>);

    impl FilesGone {
        fn of(socket: &Path) -> Self {
            let aside = socket.with_file_name("aside");
            std::fs::create_dir(&aside).unwrap();
            let moved = [socket.to_path_buf(), spyc_jar::lock::path(socket)].map(|from| {
                let to = aside.join(from.file_name().unwrap());
                std::fs::rename(&from, &to).unwrap();
                (from, to)
            });
            assert_eq!(
                socket_state(socket),
                SocketState::Missing,
                "premise: no socket and no lock file"
            );
            Self(moved.into())
        }
    }

    impl Drop for FilesGone {
        fn drop(&mut self) {
            for (from, to) in &self.0 {
                let _ = std::fs::rename(to, from);
            }
        }
    }

    /// #2512: a tab whose save names neither its jar's process nor its
    /// program is refused a start while that jar runs, its files gone for a
    /// moment. The start leaves the jar's token file as it was, never written
    /// even for a moment, so a crash midway loses nothing; and once the jar's
    /// files are back, the tab is taken back.
    #[test]
    fn a_refused_start_leaves_a_running_jars_token_and_the_tab_is_taken_back() {
        let dir = short_dir();
        let place = place_in(dir.path(), built_jar());
        crash(start(&place, None, Earlier::None).unwrap());
        let before = kept(&place);
        assert!(before[0].is_some(), "premise: the running jar's token");
        let gone = FilesGone::of(&place.socket(NAME));
        let earlier = Earlier::Unknown {
            told: false,
            saved: true,
            jarred: true,
        };
        let e = start(&place, None, earlier).err().expect("a refused start");
        assert!(
            crate::pane::earlier::refused(&e).is_some(),
            "premise: refused for the tab's earlier program: {e:#}"
        );
        assert_eq!(
            kept(&place),
            before,
            "the refused start changed the running jar's token or its owner"
        );
        drop(gone);
        let mut host = taken_back(&place).expect("the running jar is taken back");
        host.shutdown(END);
    }

    /// Two starts of one tab at once, as two spycs restoring one session make
    /// them: the first's jar is slow to bind, and the second comes meanwhile.
    /// One wins, and its token is the one kept, whatever the other did: the
    /// winner's spyc crashed, its tab is taken back.
    #[test]
    fn of_two_starts_at_once_the_one_that_wins_has_its_token_kept() {
        let dir = short_dir();
        let (began, go) = (dir.path().join("began"), dir.path().join("go"));
        let gated = crate::test_programs::gated_jar(Some(&began), &go, &built_jar());
        let slow = place_in(dir.path(), scripted_jar(dir.path(), "gated-jar", &gated));
        let place = place_in(dir.path(), built_jar());
        let first = std::thread::spawn(move || start(&slow, None, Earlier::None));
        crate::patience::until(
            "the first start's jar to run",
            Duration::from_millis(10),
            || began.exists(),
        );
        let second = {
            let place = place.clone();
            std::thread::spawn(move || start(&place, None, Earlier::None))
        };
        // A hold, not a verdict: a start that doesn't wait for the first has
        // this long to finish; one that waits passes however long it is.
        std::thread::sleep(Duration::from_secs(3));
        std::fs::write(&go, "").unwrap();
        let (mut won, mut refused) = (Vec::new(), Vec::new());
        for outcome in [first.join().unwrap(), second.join().unwrap()] {
            match outcome {
                Ok(host) => won.push(host),
                Err(e) => refused.push(format!("{e:#}")),
            }
        }
        assert_eq!(won.len(), 1, "one start wins; refused: {refused:?}");
        won.into_iter().for_each(crash);
        let mut host = taken_back(&place).unwrap_or_else(|e| {
            panic!("the winner's jar can't be taken back: {e}; refused: {refused:?}")
        });
        host.shutdown(END);
        let lock = place.socket(NAME).with_extension("sock.starting");
        assert!(!lock.exists(), "a start's lock file stayed");
    }

    /// A start that fails gives nothing back over a token another start kept
    /// since. The socket folder is wiped while the first start holds its lock,
    /// so the second takes a lock of its own and wins; once the first's jar is
    /// refused, the second's token is still there and its tab is taken back.
    #[test]
    fn a_start_that_fails_leaves_the_token_another_start_kept_since() {
        let dir = short_dir();
        let (began, go) = (dir.path().join("began"), dir.path().join("go"));
        let gated = crate::test_programs::gated_jar(Some(&began), &go, &built_jar());
        let slow = place_in(dir.path(), scripted_jar(dir.path(), "gated-jar", &gated));
        let place = place_in(dir.path(), built_jar());
        let first = std::thread::spawn(move || start(&slow, None, Earlier::None));
        crate::patience::until(
            "the first start's jar to run",
            Duration::from_millis(10),
            || began.exists(),
        );
        std::fs::remove_dir_all(place.sockets()).unwrap();
        crash(start(&place, None, Earlier::None).expect("the second start wins"));
        let winners = kept(&place);
        std::fs::write(&go, "").unwrap();
        let refused = first.join().unwrap().err().map(|e| format!("{e:#}"));
        let after = kept(&place);
        let back = taken_back(&place);
        assert!(refused.is_some(), "premise: the first start fails");
        let mut host = back.unwrap_or_else(|e| {
            panic!("the winner's jar can't be taken back: {e}; the first: {refused:?}")
        });
        host.shutdown(END);
        assert_eq!(after, winners, "(the winner's token, its owner)");
    }

    /// Two starts of one tab at once, the second's jar slow too: while the
    /// second is under way the token kept stays the first's, so a crash of
    /// either spyc, the second's before it gives anything back too, leaves a
    /// jar that can be taken back. The second is refused.
    #[test]
    fn a_start_under_way_beside_another_never_keeps_its_token_in_place_of_the_winners() {
        let dir = short_dir();
        let gated = |name: &str| {
            let began = dir.path().join(format!("{name}-began"));
            let go = dir.path().join(format!("{name}-go"));
            let script = crate::test_programs::gated_jar(Some(&began), &go, &built_jar());
            let place = place_in(dir.path(), scripted_jar(dir.path(), name, &script));
            (place, began, go)
        };
        let (first_place, first_began, first_go) = gated("first");
        let (second_place, second_began, second_go) = gated("second");
        let place = first_place.clone();
        let first = std::thread::spawn(move || start(&first_place, None, Earlier::None));
        crate::patience::until(
            "the first start's jar to run",
            Duration::from_millis(10),
            || first_began.exists(),
        );
        let firsts = kept(&place);
        let second = std::thread::spawn(move || start(&second_place, None, Earlier::None));
        // A hold, not a verdict: a second start that doesn't wait for the
        // first has this long to keep its token and run its jar.
        for _ in 0..300 {
            if second_began.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let beside = kept(&place);
        std::fs::write(&first_go, "").unwrap();
        crash(first.join().unwrap().expect("the first start wins"));
        let back = taken_back(&place);
        std::fs::write(&second_go, "").unwrap();
        let refused = second.join().unwrap().err().map(|e| format!("{e:#}"));
        let mut host = back.unwrap_or_else(|e| {
            panic!("the winner's jar can't be taken back: {e}; the second: {refused:?}")
        });
        assert!(refused.is_some(), "the second start ran a copy");
        host.shutdown(END);
        assert_eq!(
            beside, firsts,
            "the second start's token stood in its place"
        );
    }

    /// A start whose jar never runs, none there or one that won't run, gives
    /// back the token and the owner it found, and leaves none where it found
    /// none.
    #[test]
    fn a_start_whose_jar_never_runs_gives_back_the_token_it_found() {
        for found in [true, false] {
            for missing in [true, false] {
                let dir = short_dir();
                let binary = if missing {
                    dir.path().join("missing")
                } else {
                    scripted_jar(dir.path(), "old-jar", "#!/bin/sh\nexit 75\n")
                };
                let place = place_in(dir.path(), binary);
                place.prepare().unwrap();
                if found {
                    tokens::save(&place, &place.socket(NAME), b"another start's token").unwrap();
                }
                let texts = |place: &Place| kept(place).map(|f| f.map(|(text, _)| text));
                let before = texts(&place);
                assert_eq!(before[0].is_some(), found, "premise");
                let e = start(&place, None, Earlier::None).err();
                assert!(e.is_some(), "premise: the start fails");
                assert_eq!(
                    texts(&place),
                    before,
                    "(the token, its owner) after a start whose jar never ran; \
                     a jar there: {}, a token found: {found}",
                    !missing
                );
            }
        }
    }

    /// A start that can't write its token, as on a full disk, changes
    /// neither the token nor whose it says it is, and runs no jar.
    #[test]
    fn a_start_that_cant_keep_its_token_changes_nothing() {
        if rustix::process::geteuid().is_root() {
            return; // Nothing keeps root from writing there.
        }
        let dir = short_dir();
        let ran = dir.path().join("ran");
        let script = format!("#!/bin/sh\n: > '{}'\nexit 75\n", ran.display());
        let place = place_in(dir.path(), scripted_jar(dir.path(), "noting-jar", &script));
        place.prepare().unwrap();
        tokens::save(&place, &place.socket(NAME), b"an older spyc's token").unwrap();
        // An older spyc's, which recorded no owner.
        std::fs::remove_file(owner_path(&place)).unwrap();
        let before = kept(&place);
        let mode = |bits| std::fs::Permissions::from_mode(bits);
        std::fs::set_permissions(&place.tokens, mode(0o500)).unwrap();
        let e = start(&place, None, Earlier::None).err();
        std::fs::set_permissions(&place.tokens, mode(0o700)).unwrap();
        let said = e.map_or_default(|e| format!("{e:#}"));
        assert!(
            said.contains("write "),
            "premise: the token's write fails: {said}"
        );
        assert_eq!(kept(&place), before, "(the token, its owner)");
        assert!(!ran.exists(), "a jar ran without its token kept");
    }

    /// A start's token is kept before its jar runs, so before anything can
    /// ask that jar: a spyc that crashes from then on leaves a jar the next
    /// one can take back.
    #[test]
    fn a_starts_token_is_in_place_before_its_jar_runs() {
        let dir = short_dir();
        let seen = dir.path().join("seen");
        let token = place_in(dir.path(), PathBuf::new());
        let script = format!(
            "#!/bin/sh\ncat '{}' > '{}'\nexec '{}' \"$@\"\n",
            token_path(&token).display(),
            seen.display(),
            built_jar().display()
        );
        let place = place_in(dir.path(), scripted_jar(dir.path(), "looking-jar", &script));
        crash(start(&place, None, Earlier::None).unwrap());
        let token = std::fs::read_to_string(token_path(&place)).unwrap();
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), token);
        let mut host = taken_back(&place).expect("the token kept is the jar's");
        host.shutdown(END);
    }
}
