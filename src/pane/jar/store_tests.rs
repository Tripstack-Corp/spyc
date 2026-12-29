//! The jar store's sweep and the entries running spycs start their jars
//! from (#1444): a long-lived spyc of another build keeps its entry however
//! long it goes untouched, since it holds it.

// A module of its own, which the jar's source scans read as a test's.
#[cfg(test)]
mod checks {
    use std::path::{Path, PathBuf};

    use super::super::place::{HOLD, Place};
    use super::super::store;
    use super::super::test_dir::TestDir;

    /// The directory a sweep reads live jars from, made as spyc makes it.
    fn sockets(dir: &Path) -> PathBuf {
        let place = Place {
            binary: PathBuf::from("/nonexistent"),
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: dir.join("tokens"),
            hold: HOLD,
            repaint_hold: std::time::Duration::from_secs(2),
        };
        place.prepare().unwrap();
        place.sockets().to_path_buf()
    }

    /// An entry of the store at `root`, with a binary in it.
    fn entry(root: &Path, name: &str) -> PathBuf {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("spyc-jar"), b"x").unwrap();
        d
    }

    /// Make `dir` look untouched for two days.
    fn age(dir: &Path) {
        use rustix::fs::{AtFlags, CWD, Timespec, Timestamps};
        let then = Timespec {
            tv_sec: i64::try_from(crate::sysinfo::epoch_secs()).unwrap() - 2 * 86_400,
            tv_nsec: 0,
        };
        rustix::fs::utimensat(
            CWD,
            dir,
            &Timestamps {
                last_access: then,
                last_modification: then,
            },
            AtFlags::empty(),
        )
        .unwrap();
    }

    /// A spyc of another build that has run past the sweep's age with no live
    /// jar holds its entry (a shared lock on the entry's `held` file, for its
    /// life), and another spyc's sweep leaves it, so that spyc's next jar
    /// starts. An old entry nobody holds still goes.
    #[test]
    fn an_entry_a_running_spyc_holds_survives_another_spycs_sweep() {
        let dir = TestDir::new("jst");
        let root = dir.path().join("jar-bin");
        let sockets = sockets(dir.path());
        let ours = entry(&root, "2.5.0-aaaaaaaaaaaa");
        let theirs = entry(&root, "2.5.0-bbbbbbbbbbbb");
        let nobodys = entry(&root, "2.5.0-cccccccccccc");
        let held = std::fs::File::create(theirs.join(store::HELD_FILE)).unwrap();
        rustix::fs::flock(&held, rustix::fs::FlockOperation::LockShared).unwrap();
        age(&theirs);
        age(&nobodys);
        let removed = store::sweep(&root, &sockets, &ours.join("spyc-jar"), store::UNTOUCHED);
        assert!(
            theirs.join("spyc-jar").exists(),
            "the entry a running spyc holds was swept"
        );
        assert_eq!(
            removed,
            [nobodys],
            "premise: the sweep removes an old entry nobody holds"
        );
        drop(held);
    }

    /// An entry whose `held` file is a link is judged by no file the link
    /// names: the sweep leaves it, as it leaves one it can't tell is held.
    #[test]
    fn an_entry_whose_held_file_is_a_link_is_left() {
        let dir = TestDir::new("jst");
        let root = dir.path().join("jar-bin");
        let sockets = sockets(dir.path());
        let ours = entry(&root, "2.5.0-aaaaaaaaaaaa");
        let linked = entry(&root, "2.5.0-eeeeeeeeeeee");
        let elsewhere = dir.path().join("held-elsewhere");
        std::fs::write(&elsewhere, b"").unwrap();
        std::os::unix::fs::symlink(&elsewhere, linked.join(store::HELD_FILE)).unwrap();
        age(&linked);
        let removed = store::sweep(&root, &sockets, &ours.join("spyc-jar"), store::UNTOUCHED);
        assert_eq!(
            removed,
            [] as [PathBuf; 0],
            "an entry was swept on what its held file's link names"
        );
        std::fs::remove_file(linked.join(store::HELD_FILE)).unwrap();
        age(&linked);
        assert_eq!(
            store::sweep(&root, &sockets, &ours.join("spyc-jar"), store::UNTOUCHED),
            [linked],
            "premise: an old entry with no held file goes"
        );
    }

    /// What a spyc does with the entry it starts jars from (`store::start`):
    /// held, it survives another's sweep past the sweep's age; let go, it
    /// doesn't.
    #[test]
    fn the_entry_this_spyc_holds_is_left_by_another_spycs_sweep_until_let_go() {
        let dir = TestDir::new("jst");
        let root = dir.path().join("jar-bin");
        let sockets = sockets(dir.path());
        let other = entry(&root, "2.5.0-aaaaaaaaaaaa");
        let this = entry(&root, "2.5.0-dddddddddddd");
        let holding = store::hold(&this).expect("the entry is held");
        age(&this);
        let sweep = || store::sweep(&root, &sockets, &other.join("spyc-jar"), store::UNTOUCHED);
        assert!(sweep().is_empty(), "a held entry was swept");
        // Let go on every copy of the descriptor, as spyc's end does: a
        // test that forks meanwhile lends one to its child until its exec.
        rustix::fs::flock(&holding, rustix::fs::FlockOperation::Unlock).unwrap();
        drop(holding);
        age(&this);
        assert_eq!(sweep(), [this], "an entry let go and old goes");
    }

    /// #1721: a jar with no store keeps its copies in `jar-bin` beside its
    /// socket, where one a jar kept after a busy upgrade outlived it, swept
    /// by nothing. A session's sweep takes an old copy there that no live jar
    /// runs, as it takes a store's entry.
    #[test]
    fn an_old_copy_beside_the_sockets_is_swept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jst");
        let root = dir.path().join("store");
        let sockets = sockets(dir.path());
        let copies = sockets.join(spyc_jar::store::COPIES);
        std::fs::create_dir(&copies).unwrap();
        std::fs::set_permissions(&copies, std::fs::Permissions::from_mode(0o700)).unwrap();
        let old = entry(&copies, "spyc-jar.1f.2a");
        let fresh = entry(&copies, "spyc-jar.1f.2b");
        age(&old);
        let removed = store::sweep(&root, &sockets, Path::new(""), store::UNTOUCHED);
        assert_eq!(removed, [old], "the old copy goes, the fresh one stays");
        assert!(fresh.join("spyc-jar").exists(), "a fresh copy was swept");
    }

    /// A copy an upgrade made, in `jar-bin` beside the pane jars' sockets or
    /// the sessions', goes only once the sweep can lock it. One its jar holds
    /// (kept after a busy upgrade) stays however long untouched; an old one
    /// nobody holds goes from either folder.
    #[test]
    fn a_copy_goes_only_when_the_sweep_can_lock_it() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jst");
        let root = dir.path().join("store");
        let sockets = sockets(dir.path());
        let sessions = sockets.parent().unwrap().join("sessions");
        let mut held = Vec::new();
        let mut goes = Vec::new();
        for (i, jars) in [&sockets, &sessions].into_iter().enumerate() {
            let copies = jars.join(spyc_jar::store::COPIES);
            std::fs::create_dir_all(jars).unwrap();
            std::fs::set_permissions(jars, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::create_dir_all(&copies).unwrap();
            std::fs::set_permissions(&copies, std::fs::Permissions::from_mode(0o700)).unwrap();
            let kept = entry(&copies, &format!("spyc-jar.1f.{i}a"));
            let nobodys = entry(&copies, &format!("spyc-jar.1f.{i}b"));
            age(&kept);
            age(&nobodys);
            let lock = std::fs::File::open(&kept).unwrap();
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).unwrap();
            held.push((kept, lock));
            goes.push(nobodys);
        }
        let mut removed = store::sweep(&root, &sockets, Path::new(""), store::UNTOUCHED);
        removed.sort();
        for (kept, lock) in held {
            assert!(
                kept.join("spyc-jar").exists(),
                "a copy its jar holds was swept: {kept:?}"
            );
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock).unwrap();
        }
        assert_eq!(
            removed, goes,
            "an old copy nobody holds goes, from either folder"
        );
    }

    /// A copy a jar was making when it was killed keeps its hidden
    /// `.<name>.making` name; old and lockable alone, it goes, and one a jar
    /// is making (locked) stays.
    #[test]
    fn a_copy_left_half_made_goes_once_old_and_unlocked() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("jst");
        let sockets = sockets(dir.path());
        let copies = sockets.join(spyc_jar::store::COPIES);
        std::fs::create_dir_all(&copies).unwrap();
        std::fs::set_permissions(&copies, std::fs::Permissions::from_mode(0o700)).unwrap();
        let left = entry(&copies, ".spyc-jar.1f.1a.making");
        let making = entry(&copies, ".spyc-jar.1f.1b.making");
        age(&left);
        age(&making);
        let lock = std::fs::File::open(&making).unwrap();
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).unwrap();
        let removed = store::sweep(
            &dir.path().join("store"),
            &sockets,
            Path::new(""),
            store::UNTOUCHED,
        );
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock).unwrap();
        assert_eq!(
            removed,
            [left],
            "the half-made copy nobody holds goes, not the one being made"
        );
    }

    /// A stand-in for `spyc-jar` in `dir`, which says it is this build's, and
    /// first runs `in_store` when it runs as the store's copy.
    fn stand_in(dir: &Path, in_store: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("spyc-jar");
        crate::fork_lock::write_file(
            &path,
            format!(
                "#!/bin/sh\ncase \"$0\" in */jar-bin/*) {in_store};; esac\nprintf '%s\\n%s\\n' '{}' '{}'\n",
                store::OURS.commit,
                store::OURS.built
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// #1954: a copy that fails its run in the store is no entry, so no jar is
    /// asked to upgrade to it (`app::jar_upgrades` names an entry alone), even
    /// when the `spyc-jar` it was copied from runs.
    #[test]
    fn a_copy_that_fails_its_run_is_no_entry() {
        let dir = TestDir::new("jst");
        let source = stand_in(dir.path(), "exit 1");
        let got = store::install(&dir.path().join("jar-bin"), &source, store::OURS);
        assert!(
            matches!(&got, store::Binary::Beside(at, why) if *at == source && why.contains("failed")),
            "a copy that failed its run was given: {got:?}"
        );
    }

    /// #1954: an entry has run once by the time it is given, so macOS has
    /// checked it before any jar validates it: spyc asks no jar before it
    /// has an entry to name.
    #[test]
    fn an_entry_has_run_before_it_is_given() {
        let dir = TestDir::new("jst");
        let ran = dir.path().join("ran");
        let source = stand_in(dir.path(), &format!("echo \"$1\" >> '{}'", ran.display()));
        let got = store::install(&dir.path().join("jar-bin"), &source, store::OURS);
        assert!(matches!(got, store::Binary::Entry(_)), "{got:?}");
        assert_eq!(
            std::fs::read_to_string(&ran).unwrap_or_default(),
            "build-info\n",
            "the entry's runs before it was given"
        );
    }

    /// #2688: with no thread to be had the store isn't marked as started, so
    /// the next jar asks again instead of waiting for a worker that never was.
    #[test]
    fn a_store_no_thread_could_be_had_for_is_started_by_the_next_to_ask() {
        static LOOK: store::Look = store::Look::new();
        let dir = TestDir::new("jst");
        let at = |name: &str| dir.path().join(name);
        let look = || store::start_unless(&LOOK, at("jar-bin"), at("spyc-jar"), at("jars"));
        let refused = crate::threads::with_no_threads(look);
        let said = format!("{:#}", refused.expect_err("no thread to be had"));
        assert!(said.contains("no thread"), "{said}");
        look().expect("the next to ask starts it");
        let got = LOOK.binary_while(|| true);
        assert!(matches!(got, Some(store::Binary::None(_))), "{got:?}");
    }

    /// #1612: a tab waits on the outcome while another asks for a new look. With
    /// no thread to be had for that look, the last outcome stands: the tab that
    /// waits hears why, rather than wait for a worker that never was.
    #[test]
    fn a_new_look_no_thread_could_be_had_for_leaves_the_last_outcome() {
        static LOOK: store::Look = store::Look::new();
        let dir = TestDir::new("jst");
        let at = |name: &str| dir.path().join(name);
        let look = || store::start_unless(&LOOK, at("jar-bin"), at("spyc-jar"), at("jars"));
        look().expect("a first look");
        let none = |got: Option<store::Binary>| matches!(got, Some(store::Binary::None(_)));
        assert!(none(LOOK.binary_while(|| true)), "premise: there is none");
        assert!(crate::threads::with_no_threads(look).is_err(), "premise");
        assert!(none(LOOK.ready()), "who waits on it would wait for good");
    }

    /// #1612: a tab may ask for a new look as soon as the last one has landed,
    /// before that one's worker has gone. The worker's end says nothing of the
    /// new look, whose tabs would hear that no `spyc-jar` was found.
    #[test]
    fn a_look_that_has_landed_never_ends_the_next() {
        static LOOK: store::Look = store::Look::new();
        let mut first = store::Lands(Some(&LOOK));
        first.land(store::Binary::None("the first's".to_string()));
        // As `start_unless` begins another.
        LOOK.land(None);
        drop(first);
        assert_eq!(LOOK.ready(), None, "the new look, still at work, was ended");
    }

    /// A worker that ends before it lands still ends its look.
    #[test]
    fn a_look_whose_worker_ends_early_lands() {
        static LOOK: store::Look = store::Look::new();
        drop(store::Lands(Some(&LOOK)));
        let got = LOOK.ready();
        assert!(matches!(got, Some(store::Binary::None(_))), "{got:?}");
    }

    /// #1612: `^a R` once `spyc-jar` is mended, while a look that read it
    /// before is still at work: the tab starts from the one there now, and isn't
    /// told what that look found.
    #[test]
    fn a_start_asked_during_a_look_goes_by_what_is_there_as_it_asks() {
        static LOOK: store::Look = store::Look::new();
        let dir = TestDir::new("jst");
        let at = |name: &str| dir.path().join(name);
        let (ran, go) = (at("ran"), at("go"));
        crate::fork_lock::write_program(at("old"), "#!/bin/sh\necho feedc0ffee\n").unwrap();
        let held = crate::test_programs::gated_jar(Some(&ran), &go, &at("old"));
        crate::fork_lock::write_program(at("spyc-jar"), held).unwrap();
        let start = || store::start_unless(&LOOK, at("jar-bin"), at("spyc-jar"), at("jars"));
        assert!(start().expect("a look"), "premise: it began");
        let mut mended = false;
        let got = store::ask_of(&LOOK, start, || {
            if !mended {
                crate::patience::until(
                    "the look to run the old one",
                    std::time::Duration::from_millis(5),
                    || ran.exists(),
                );
                std::fs::remove_file(at("spyc-jar")).unwrap();
                stand_in(dir.path(), ":");
                std::fs::write(&go, "").unwrap();
                mended = true;
            }
            true
        });
        let got = got.expect("a thread");
        assert!(matches!(got, Some(store::Binary::Entry(_))), "{got:?}");
    }
}
