//! What the listing watches take of the user's inotify budget (#888): on a
//! real inotify where one is to be had, and against a stand-in that runs out.

use super::{Slots, WatchNote, Watches};
use crate::app::App;
use notify::RecursiveMode;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `dir` and every directory beneath it.
fn dirs(dir: &Path) -> Vec<PathBuf> {
    let mut all = vec![dir.to_path_buf()];
    let mut next = 0;
    while next < all.len() {
        for entry in std::fs::read_dir(&all[next]).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                all.push(entry.path());
            }
        }
        next += 1;
    }
    all
}

/// An inotify with `room` watches left, as `notify` drives it: a recursive
/// watch takes one for each directory, and one that runs out keeps those it
/// took. Letting go of a directory lets go of what a recursive watch took
/// beneath it, and of nothing else.
#[derive(Default)]
struct Tight {
    room: usize,
    held: BTreeSet<PathBuf>,
    whole: BTreeSet<PathBuf>,
}

impl Watches for Tight {
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
        let wanted = match mode {
            RecursiveMode::Recursive => {
                self.whole.insert(dir.to_path_buf());
                dirs(dir)
            }
            RecursiveMode::NonRecursive => {
                assert!(!self.whole.contains(dir), "{dir:?} loses what's beneath");
                vec![dir.to_path_buf()]
            }
        };
        for dir in wanted {
            if !self.held.contains(&dir) && self.held.len() == self.room {
                return false;
            }
            self.held.insert(dir);
        }
        true
    }

    fn unwatch(&mut self, dir: &Path) {
        let whole = self.whole.remove(dir);
        self.held
            .retain(|held| held != dir && !(whole && held.starts_with(dir)));
    }
}

/// A watch that runs out of budget partway gives back what it took. The
/// listing itself is still watched, and so are the config dirs beneath it.
#[test]
fn a_listing_watch_that_runs_out_gives_back_what_it_took() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, elsewhere) = (tmp.path().join("home"), tmp.path().join("elsewhere"));
    let config = home.join("config");
    for d in [&config, &elsewhere] {
        std::fs::create_dir_all(d).unwrap();
    }
    for i in 0..20 {
        std::fs::create_dir(home.join(format!("d{i}"))).unwrap();
    }
    let (mut slots, mut w) = (
        Slots::default(),
        Tight {
            room: 10,
            ..Tight::default()
        },
    );
    slots.sync_config(&mut w, vec![config.clone()]);
    slots.sync_listing(&mut w, &home, None, None, None, None);
    assert_eq!(w.held, BTreeSet::from([home, config.clone()]));

    slots.sync_listing(&mut w, &elsewhere, None, None, None, None);
    assert_eq!(w.held, BTreeSet::from([config, elsewhere]));
}

/// A tree past the bound is watched at its top alone, so what the preview
/// shows beneath it is watched on its own. A tree within the bound is watched
/// whole, and once it has grown past the bound it isn't.
#[test]
fn a_preview_beneath_a_listing_watched_at_its_top_is_watched_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let (large, small) = (tmp.path().join("large"), tmp.path().join("small"));
    for dir in [&large, &small] {
        std::fs::create_dir_all(dir.join("docs")).unwrap();
    }
    for i in 0..10 {
        std::fs::create_dir(large.join(format!("d{i}"))).unwrap();
    }
    let (mut slots, mut w) = (
        Slots {
            bound: Some(4),
            ..Slots::default()
        },
        Tight {
            room: usize::MAX,
            ..Tight::default()
        },
    );
    let previewed = |dir: &Path| dir.join("docs/a.md");
    slots.sync_listing(&mut w, &large, None, None, None, Some(&previewed(&large)));
    assert_eq!(w.held, BTreeSet::from([large.clone(), large.join("docs")]));
    assert_eq!(slots.went_flat.take(), Some(large));

    slots.sync_listing(&mut w, &small, None, None, None, Some(&previewed(&small)));
    assert_eq!(w.held, BTreeSet::from([small.clone(), small.join("docs")]));
    assert_eq!(slots.went_flat, None);

    for i in 0..10 {
        std::fs::create_dir(small.join(format!("d{i}"))).unwrap();
    }
    slots.recount(&mut w);
    assert_eq!(w.held, BTreeSet::from([small.clone(), small.join("docs")]));
    assert_eq!(slots.went_flat, Some(small));
}

/// The watcher goes through links to folders, so the count does too: a small
/// folder of links to a large tree is too large itself.
#[test]
fn folders_reached_through_a_link_count() {
    let tmp = tempfile::tempdir().unwrap();
    let (links, large) = (tmp.path().join("links"), tmp.path().join("large"));
    for i in 0..10 {
        std::fs::create_dir_all(large.join(format!("d{i}"))).unwrap();
    }
    std::fs::create_dir(&links).unwrap();
    std::os::unix::fs::symlink(&large, links.join("large")).unwrap();
    let mut slots = Slots {
        bound: Some(4),
        ..Slots::default()
    };
    let mut w = Tight {
        room: usize::MAX,
        ..Tight::default()
    };
    slots.sync_listing(&mut w, &links, None, None, None, None);
    assert_eq!(slots.went_flat, Some(links));
}

/// Whichever column's tree nears the bound asks for the next count, and not
/// for every folder made in it: a build beside a tree at the bound isn't
/// counted a folder at a time.
#[test]
fn either_column_growing_asks_for_a_count_but_not_at_each_folder() {
    use notify::event::CreateKind;
    let tmp = tempfile::tempdir().unwrap();
    let (small, full) = (tmp.path().join("small"), tmp.path().join("full"));
    std::fs::create_dir(&small).unwrap();
    for i in 0..23 {
        std::fs::create_dir_all(full.join(format!("d{i}"))).unwrap();
    }
    for (left, right) in [(&small, &full), (&full, &small)] {
        let mut slots = Slots {
            bound: Some(24),
            ..Slots::default()
        };
        let mut w = Tight {
            room: usize::MAX,
            ..Tight::default()
        };
        slots.sync_listing(&mut w, left, None, Some(right), None, None);
        assert_eq!(slots.went_flat, None, "premise: both are watched whole");
        let folder = notify::EventKind::Create(CreateKind::Folder);
        let made = || Ok(notify::Event::new(folder));
        let asked: Vec<bool> = (0..3).map(|_| slots.growth.saw_growth(&made())).collect();
        assert_eq!(asked, [false, false, true]);
    }
}

/// What inotify's watcher says once its queue has overflowed: that events were
/// dropped, and not where.
fn dropped() -> notify::Event {
    notify::Event::new(notify::EventKind::Other).set_flag(notify::event::Flag::Rescan)
}

/// Events the watcher dropped may have told of folders, so the trees are
/// counted again, once for all that was dropped until they have been.
#[test]
fn dropped_events_ask_for_a_count() {
    let tmp = tempfile::tempdir().unwrap();
    let mut slots = Slots {
        bound: Some(24),
        ..Slots::default()
    };
    let mut w = Tight {
        room: usize::MAX,
        ..Tight::default()
    };
    let dropped = Ok(dropped());
    assert!(!slots.growth.saw_growth(&dropped), "nothing to count");
    slots.sync_listing(&mut w, tmp.path(), None, None, None, None);
    for _ in 0..2 {
        assert!(slots.growth.saw_growth(&dropped));
        assert!(!slots.growth.saw_growth(&dropped), "asked for once");
        slots.recount(&mut w);
    }
}

/// Both columns on one tree, or one inside the other, are let go of together
/// once a watch was refused.
#[test]
fn both_columns_are_let_go_of_when_the_budget_is_spent() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let inside = home.join("inside");
    std::fs::create_dir_all(inside.join("deep")).unwrap();
    for right in [&home, &inside] {
        let (mut slots, mut w) = (
            Slots::default(),
            Tight {
                room: usize::MAX,
                ..Tight::default()
            },
        );
        slots.sync_listing(&mut w, &home, None, Some(right), None, None);
        assert!(w.held.contains(&inside.join("deep")), "premise: held whole");
        let refused = Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch));
        assert!(slots.growth.saw_growth(&refused));
        assert!(!slots.growth.saw_growth(&refused), "asked for once");
        slots.recount(&mut w);
        assert_eq!(w.held, BTreeSet::from([home.clone(), right.clone()]));
    }
}

/// The user is told which listing isn't followed all the way down.
#[test]
fn a_listing_too_large_to_watch_is_flashed() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        assert!(!app.apply_watch_notes(), "nothing landed");
        let large = WatchNote::TooLarge(PathBuf::from("/srv/large"));
        app.runtime.watch_notes.land(large);
        assert!(app.apply_watch_notes());
        assert_eq!(
            app.state.flash.as_ref().map(|f| f.text.as_str()),
            Some("/srv/large has too many folders to watch: changes far down aren't followed")
        );
    });
}

/// What the watcher dropped is found on disk: both columns are read again, and
/// once.
#[test]
fn both_columns_are_read_again_once_events_were_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = (root.join("a"), root.join("b"));
        for dir in [&a, &b] {
            std::fs::create_dir(dir).unwrap();
        }
        let mut app = App::test_app(a.clone());
        app.open_second_commander_at(&b);
        let mut ctx = crate::app::RunCtx::for_test();
        for dir in [&a, &b] {
            std::fs::create_dir(dir.join("new")).unwrap();
        }
        ctx.fs_pending.push(dropped());
        let now = ctx.last_refresh;
        app.ingest_fs_and_maybe_refresh(now, &mut ctx);
        app.ingest_fs_and_maybe_refresh(now + Duration::from_secs(2), &mut ctx);
        let every = Duration::from_millis(5);
        crate::patience::until("both columns to list it", every, || {
            app.apply_file_outcomes();
            app.state.active_sides().all(|side| {
                let rows = &app.state.col(side).rows;
                rows.iter().any(|row| row.path.ends_with("new"))
            })
        });
        assert!(ctx.last_event_at.is_none(), "nothing more to read");
    });
}

/// The cursor stays on its file in each column, whatever came above it.
#[test]
fn the_cursors_stay_on_their_files_once_events_were_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let (a, b) = (root.join("a"), root.join("b"));
        for dir in [&a, &b] {
            std::fs::create_dir(dir).unwrap();
            for name in ["old", "under"] {
                std::fs::write(dir.join(name), "").unwrap();
            }
        }
        let mut app = App::test_app(a.clone());
        app.state.chdir(&a).unwrap();
        app.open_second_commander_at(&b);
        for side in app.state.active_sides() {
            let col = app.state.col_mut(side);
            let at = col.rows.iter().position(|row| row.path.ends_with("under"));
            col.cursor.index = at.expect("the file is listed");
        }
        for dir in [&a, &b] {
            std::fs::write(dir.join("above"), "").unwrap();
        }
        let mut ctx = crate::app::RunCtx::for_test();
        ctx.fs_pending.push(dropped());
        let now = ctx.last_refresh;
        app.ingest_fs_and_maybe_refresh(now, &mut ctx);
        app.ingest_fs_and_maybe_refresh(now + Duration::from_secs(2), &mut ctx);
        let every = Duration::from_millis(5);
        crate::patience::until("both columns to list it", every, || {
            app.apply_file_outcomes();
            app.state.active_sides().all(|side| {
                let rows = &app.state.col(side).rows;
                rows.iter().any(|row| row.path.ends_with("above"))
            })
        });
        for (side, dir) in app.state.active_sides().zip([&a, &b]) {
            let col = app.state.col(side);
            assert_eq!(col.rows[col.cursor.index].path, dir.join("under"));
        }
    });
}

#[cfg(target_os = "linux")]
mod real {
    use super::super::{WatchCommand, WatchNote, listening_for, spawn_watch_worker};
    use crate::app::Message;
    use crate::fs::WakingSender;
    use crate::patience;
    use notify::{RecommendedWatcher, RecursiveMode, Watcher};
    use std::collections::HashSet;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, Sender};
    use std::time::Duration;

    /// The most one listing may hold, and what it may grow past that before
    /// it is counted again.
    const MOST: usize = 16_384;
    const SLACK: usize = MOST / 8;

    /// The inodes of `dir` and of every directory beneath it.
    fn inodes(dir: &Path) -> HashSet<u64> {
        super::dirs(dir)
            .iter()
            .map(|d| std::fs::metadata(d).unwrap().ino())
            .collect()
    }

    /// The inodes the inotify descriptor `fd` of this process watches, by `/proc`; none
    /// for one that has closed. They are named without their disk, so another watcher's
    /// may have the same number.
    fn watched_by(fd: &str) -> Vec<u64> {
        let info = std::fs::read_to_string(Path::new("/proc/self/fdinfo").join(fd));
        info.unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with("inotify "))
            .filter_map(|line| line.split_once(" ino:")?.1.split(' ').next())
            .filter_map(|ino| u64::from_str_radix(ino, 16).ok())
            .collect()
    }

    /// The descriptor of this process that watches `inode` and nothing else.
    fn watching_alone(inode: u64) -> Option<String> {
        std::fs::read_dir("/proc/self/fdinfo")
            .unwrap()
            .map(|fd| fd.unwrap().file_name().into_string().unwrap())
            .find(|fd| watched_by(fd) == [inode])
    }

    /// A watch worker, and what it hears.
    struct Worker {
        tx: Arc<Sender<WatchCommand>>,
        heard: Receiver<Message>,
        notes: Receiver<WatchNote>,
        barriers: tempfile::TempDir,
        settled: usize,
        /// Its inotify descriptor: the tests beside this one have watchers too.
        inotify: String,
    }

    impl Worker {
        fn start() -> Self {
            let (msg_tx, heard) = std::sync::mpsc::channel();
            let (notes_tx, notes) = std::sync::mpsc::channel();
            let tell = WakingSender::new(notes_tx, Arc::new(|| {}));
            let barriers = tempfile::tempdir().unwrap();
            let first = barriers.path().join("first");
            std::fs::create_dir(&first).unwrap();
            let inode = std::fs::metadata(&first).unwrap().ino();
            let tx = spawn_watch_worker(&msg_tx, vec![first], tell).expect("a watcher");
            let mut inotify = None;
            patience::until("the worker's own watch", Duration::from_millis(5), || {
                inotify = watching_alone(inode);
                inotify.is_some()
            });
            Self {
                tx,
                heard,
                notes,
                barriers,
                settled: 0,
                inotify: inotify.unwrap(),
            }
        }

        /// How many of `inodes` this worker watches.
        fn held(&self, inodes: &HashSet<u64>) -> usize {
            let watched = watched_by(&self.inotify);
            watched.iter().filter(|ino| inodes.contains(ino)).count()
        }

        /// Watch `dir` as the listing, and wait until the worker has.
        fn show(&mut self, dir: &Path) {
            let _ = self.tx.send(WatchCommand::SyncListing {
                number: 0,
                dir: dir.to_path_buf(),
                gitdir: None,
                dir_right: None,
                gitdir_right: None,
                preview: None,
            });
            self.settle();
        }

        /// Wait until the worker has done everything asked of it so far: it
        /// takes its commands in order, so once a last one shows, it has.
        fn settle(&mut self) {
            self.settled += 1;
            let barrier = self.barriers.path().join(self.settled.to_string());
            std::fs::create_dir(&barrier).unwrap();
            let inode = inodes(&barrier);
            let _ = self.tx.send(WatchCommand::SyncConfigParents(vec![barrier]));
            patience::until(
                "the worker's last command",
                Duration::from_millis(5),
                || self.held(&inode) == 1,
            );
        }

        /// Wait until the watcher reports `path`.
        fn hears(&self, path: &Path) {
            self.hears_one("the watcher's event", |ev| names(ev, path));
        }

        /// Wait for an event that `wanted` takes.
        fn hears_one(&self, what: &str, wanted: impl Fn(&notify::Event) -> bool) {
            patience::until(what, Duration::from_millis(5), || {
                (self.heard.try_iter()).any(|m| matches!(m, Message::FsEvent(ev) if wanted(&ev)))
            });
        }
    }

    fn names(ev: &notify::Event, path: &Path) -> bool {
        ev.paths.iter().any(|p| p == path)
    }

    fn canonical(tmp: &tempfile::TempDir) -> PathBuf {
        std::fs::canonicalize(tmp.path()).unwrap()
    }

    /// Make `n` directories in `dir`; the last one made.
    fn fill(dir: &Path, n: usize) -> PathBuf {
        for i in 0..n {
            std::fs::create_dir(dir.join(i.to_string())).unwrap();
        }
        dir.join((n - 1).to_string())
    }

    /// A tree past the bound is watched at its top alone, where changes are
    /// still heard, and leaving it holds none of it.
    #[test]
    fn a_large_tree_takes_no_more_than_the_bound() {
        let (tree, small) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = canonical(&tree);
        let below = root.join("below");
        std::fs::create_dir(&below).unwrap();
        fill(&below, MOST + 100);
        let all = inodes(&root);

        let mut worker = Worker::start();
        worker.show(&root);
        let holds = worker.held(&all);
        assert!(holds <= MOST, "holds {holds} of {}", all.len());
        std::fs::write(root.join("new"), "").unwrap();
        worker.hears(&root.join("new"));

        worker.show(small.path());
        assert_eq!(worker.held(&all), 0, "left, and still held");
        worker.show(&root);
        let mut told: Vec<_> = worker.notes.try_iter().collect();
        told.retain(|note| matches!(note, WatchNote::TooLarge(_)));
        assert_eq!(told, [WatchNote::TooLarge(root)], "told once");
    }

    /// What another watcher of this process holds isn't the worker's.
    #[test]
    fn another_watchers_folders_arent_counted() {
        let (tree, small) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fill(tree.path(), 3);
        let mut beside = RecommendedWatcher::new(|_| {}, listening_for()).unwrap();
        beside.watch(tree.path(), RecursiveMode::Recursive).unwrap();
        let mut worker = Worker::start();
        worker.show(small.path());
        assert_eq!(worker.held(&inodes(tree.path())), 0);
        worker.show(tree.path());
        assert_eq!(worker.held(&inodes(tree.path())), 4);
    }

    /// What spyc reads itself takes no room in inotify's queue.
    #[test]
    fn a_read_is_never_reported() {
        let tree = tempfile::tempdir().unwrap();
        let root = canonical(&tree);
        std::fs::write(root.join("old"), "").unwrap();
        let (tx, heard) = std::sync::mpsc::channel();
        let mut watcher = RecommendedWatcher::new(tx, listening_for()).unwrap();
        watcher.watch(&root, RecursiveMode::Recursive).unwrap();
        assert_eq!(std::fs::read(root.join("old")).unwrap(), b"");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::write(root.join("new"), "").unwrap();
        let first = heard.recv().unwrap().unwrap();
        assert_eq!(first.paths, [root.join("new")], "{first:?}");
    }

    /// A small tree is watched whole: a change far down is heard.
    #[test]
    fn a_small_tree_is_watched_whole() {
        let tree = tempfile::tempdir().unwrap();
        let root = canonical(&tree);
        let deep = root.join("a/b/c");
        std::fs::create_dir_all(&deep).unwrap();
        let mut worker = Worker::start();
        worker.show(&root);
        std::fs::write(deep.join("new"), "").unwrap();
        worker.hears(&deep.join("new"));
        assert_eq!(worker.held(&inodes(&root)), 4);
        let told: Vec<_> = worker.notes.try_iter().collect();
        let listening = WatchNote::Listening {
            number: 0,
            listed: vec![root],
        };
        assert_eq!(told, [listening], "nothing else");
    }

    /// A tree that grows past the bound under its watch is let go of too. The
    /// folders come faster than inotify's queue holds them, so the last one is
    /// heard, or what was dropped is: the listing is read again for it.
    #[test]
    fn a_tree_that_grows_past_the_bound_is_let_go_of() {
        let tree = tempfile::tempdir().unwrap();
        let root = canonical(&tree);
        let mut worker = Worker::start();
        worker.show(&root);
        fill(&root, MOST + 2 * SLACK - 1);
        // An event dropped before the last folder says nothing of it.
        let _ = worker.heard.try_iter().count();
        let last = root.join("last");
        std::fs::create_dir(&last).unwrap();
        worker.hears_one("the last folder, or that events were dropped", |ev| {
            names(ev, &last) || ev.need_rescan()
        });
        worker.settle();
        let held = worker.held(&inodes(&root));
        assert!(held <= MOST + SLACK, "holds {held}");
        std::fs::write(root.join("new"), "").unwrap();
        worker.hears(&root.join("new"));
    }

    /// A whole tree moved in under the watch is one event, and counts whole.
    /// Nothing is heard between the one watch and the next, so the listing is
    /// to be read again after it.
    #[test]
    fn a_large_tree_moved_in_is_let_go_of() {
        let (tree, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = canonical(&tree);
        let big = from.path().join("big");
        std::fs::create_dir(&big).unwrap();
        fill(&big, MOST + 100);
        let mut worker = Worker::start();
        worker.show(&root);
        std::fs::rename(&big, root.join("big")).unwrap();
        worker.hears(&root.join("big"));
        worker.hears_one("the listing to be read again", |ev| {
            ev.need_rescan() && names(ev, &root)
        });
        let held = worker.held(&inodes(&root));
        assert!(held <= MOST, "holds {held}");
        std::fs::write(root.join("new"), "").unwrap();
        worker.hears(&root.join("new"));
    }
}
