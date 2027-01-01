//! #2646: a listed folder that is removed and made again is followed, on the
//! watcher of the system the tests run on.

use super::above::Heard;
use super::{Slots, WatchCommand, Watches, spawn_watch_worker};
use crate::app::Message;
use crate::fs::WakingSender;
use crate::patience;
use notify::event::{CreateKind, Flag, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, RecursiveMode};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// A watch worker that shows `a/out` in a folder of its own, and what the loop
/// is sent.
struct Shown {
    _root: tempfile::TempDir,
    out: PathBuf,
    _worker: Arc<Sender<WatchCommand>>,
    heard: Receiver<Message>,
}

impl Shown {
    fn new() -> Self {
        Self::in_columns(false)
    }

    /// `a/out` in one column, or in `both`.
    fn in_columns(both: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let out = root.path().canonicalize().unwrap().join("a/out");
        std::fs::create_dir_all(out.join("sub")).unwrap();
        let (msg_tx, heard) = channel();
        let (say, notes) = channel();
        let say = WakingSender::new(say, Arc::new(|| {}));
        let worker = spawn_watch_worker(&msg_tx, Vec::new(), say).expect("a watcher");
        let asked = WatchCommand::SyncListing {
            number: 1,
            dir: out.clone(),
            gitdir: None,
            dir_right: both.then(|| out.clone()),
            gitdir_right: None,
            preview: None,
        };
        worker.send(asked).unwrap();
        notes.recv().expect("the listing is watched");
        let shown = Self {
            _root: root,
            out,
            _worker: worker,
            heard,
        };
        shown.hears_a_new_file();
        shown
    }

    /// Make new files in the folder until one is heard of. No name is used
    /// twice, so none of a folder that has gone is taken for one. Returns all
    /// that was heard until then.
    fn hears_a_new_file(&self) -> Vec<Event> {
        let (mut made, mut heard) = (Vec::new(), Vec::new());
        patience::until("a file made there", Duration::from_millis(20), || {
            let new = tempfile::Builder::new()
                .prefix("late-")
                .tempfile_in(&self.out);
            let (_, path) = new.unwrap().keep().unwrap();
            made.push(path);
            heard.extend(self.heard.try_iter().map(|message| match message {
                Message::FsEvent(event) => event,
                _ => panic!("no event"),
            }));
            let is_new = |path: &PathBuf| made.contains(path);
            heard.iter().any(|event| event.paths.iter().any(is_new))
        });
        heard
    }
}

/// Removed with what it held and made again, at once or after a while, moved
/// away for another, and gone with the folder that held it, or some time before it.
#[test]
fn a_folder_made_again_is_followed() {
    type Remake = fn(&Path);
    let remakes: [(&str, Remake); 5] = [
        ("at once", |out| {
            std::fs::remove_dir_all(out).unwrap();
            std::fs::create_dir(out).unwrap();
        }),
        ("later", |out| {
            std::fs::remove_dir_all(out).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            std::fs::create_dir(out).unwrap();
        }),
        ("moved away", |out| {
            std::fs::rename(out, out.with_file_name("old")).unwrap();
            std::fs::create_dir(out).unwrap();
        }),
        ("with its parent", |out| {
            std::fs::remove_dir_all(out.parent().unwrap()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            std::fs::create_dir_all(out).unwrap();
        }),
        ("before its parent", |out| {
            std::fs::remove_dir_all(out).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            std::fs::remove_dir(out.parent().unwrap()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            std::fs::create_dir_all(out).unwrap();
        }),
    ];
    for (how, remake) in remakes {
        // A program stands in it, as spyc itself does in the folder it shows:
        // on Linux the old folder then lives on, and its end isn't told.
        for held in [false, true] {
            let shown = Shown::new();
            let _held = held.then(|| std::fs::File::open(&shown.out).unwrap());
            eprintln!("made again {how}, held: {held}");
            remake(&shown.out);
            shown.hears_a_new_file();
        }
    }
}

/// What happens beside the folder wakes nobody: a file made in it later is
/// heard, and nothing of those before it.
#[test]
fn what_is_made_beside_the_folder_wakes_nobody() {
    let shown = Shown::new();
    for n in 0..20 {
        std::fs::write(shown.out.with_file_name(format!("beside-{n}")), "").unwrap();
    }
    for event in shown.hears_a_new_file() {
        let within = event.paths.iter().all(|path| path.starts_with(&shown.out));
        assert!(within && !event.need_rescan(), "{event:?}");
    }
}

/// One that both columns show is followed each time it is made again.
#[test]
fn a_folder_in_both_columns_made_again_is_followed() {
    let shown = Shown::in_columns(true);
    for _ in 0..3 {
        std::fs::remove_dir_all(&shown.out).unwrap();
        std::fs::create_dir(&shown.out).unwrap();
        shown.hears_a_new_file();
    }
}

/// To read the folder, one in it and the one above wakes nobody, or each look
/// would ask for the next.
#[test]
fn reading_the_folders_wakes_nobody() {
    let shown = Shown::new();
    std::fs::write(shown.out.join("sub/read"), "text").unwrap();
    shown.hears_a_new_file();
    for _ in 0..20 {
        for dir in [&shown.out, &shown.out.join("sub"), &shown.out.join("..")] {
            assert!(std::fs::read_dir(dir).unwrap().count() > 0);
        }
        std::fs::read(shown.out.join("sub/read")).unwrap();
    }
    for event in shown.hears_a_new_file() {
        let new = |path: &PathBuf| path.to_string_lossy().contains("/late-");
        let folder = |path: &PathBuf| *path == shown.out;
        let is_made = event.paths.iter().all(|path| new(path) || folder(path));
        assert!(is_made && !event.need_rescan(), "{event:?}");
    }
}

/// A watcher whose watches are of the folder that had the path then, as
/// inotify's are.
#[derive(Default)]
struct ByInode(HashMap<PathBuf, (RecursiveMode, u64)>);

fn inode(dir: &Path) -> Option<u64> {
    Some(std::fs::metadata(dir).ok()?.ino())
}

impl ByInode {
    /// Whether what happens in the folder now at `dir` is heard.
    fn hears(&self, dir: &Path) -> bool {
        self.0.iter().any(|(held, (mode, was))| {
            let reaches =
                held == dir || (*mode == RecursiveMode::Recursive && dir.starts_with(held));
            reaches && inode(held) == Some(*was)
        })
    }
}

impl Watches for ByInode {
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
        let Some(is) = inode(dir) else {
            return false;
        };
        self.0.insert(dir.to_path_buf(), (mode, is));
        true
    }

    fn unwatch(&mut self, dir: &Path) {
        let held = self.0.remove(dir);
        if held.is_some_and(|(mode, _)| mode == RecursiveMode::Recursive) {
            self.0.retain(|beneath, _| !beneath.starts_with(dir));
        }
    }
}

fn following() -> Slots {
    Slots {
        follows: true,
        ..Slots::default()
    }
}

/// On a watcher that follows no path, a look finds the listing made again, with
/// the git folder in it, and the nearest folder above while there is none.
#[test]
fn a_look_watches_what_is_there_now() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (parent, out) = (root.join("a"), root.join("a/out"));
    let git = out.join(".git");
    std::fs::create_dir_all(&git).unwrap();
    // Each lives on, so that no inode is used twice.
    let _stands_in = [&parent, &out, &git].map(|dir| std::fs::File::open(dir).unwrap());
    // The listing watched whole, and at its top alone.
    for bound in [None, Some(0)] {
        let (mut slots, mut w) = (following(), ByInode::default());
        slots.bound = bound;
        slots.sync_listing(&mut w, &out, Some(&git), None, None, None);
        assert!(w.hears(&out) && w.hears(&parent), "premise");

        std::fs::rename(&parent, root.join(format!("old-{bound:?}"))).unwrap();
        slots.look_again(&mut w);
        assert!(w.hears(&root), "its parent made again would go unheard");

        std::fs::create_dir(&parent).unwrap();
        slots.look_again(&mut w);
        assert!(w.hears(&parent), "it would go unheard, made again");

        std::fs::create_dir_all(&git).unwrap();
        assert!(!w.hears(&out), "premise: it has no watch");
        assert_eq!(slots.look_again(&mut w), std::slice::from_ref(&out));
        assert!(w.hears(&out) && w.hears(&git), "{bound:?}");
    }
}

/// A look at one column takes no watch from the other, nor from a config file
/// in the folder above.
#[test]
fn a_look_leaves_the_other_watches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (left, right) = (root.join("left"), root.join("b/right"));
    std::fs::create_dir(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    let (mut slots, mut w) = (following(), ByInode::default());
    slots.sync_config(&mut w, vec![root.clone()]);
    slots.sync_listing(&mut w, &left, None, Some(&right), None, None);
    std::fs::remove_dir(&left).unwrap();
    slots.look_again(&mut w);
    assert!(w.hears(&right) && w.hears(&root));
    slots.tell_above();
    let saved = Event::new(EventKind::Create(CreateKind::File));
    let saved = saved.add_path(root.join(".spycrc.toml"));
    assert_eq!(slots.places.hear(&saved), Heard::News, "a config file");
}

/// The worker looks as the listing or a folder on the way to it comes or goes,
/// asked once until it does. What is beside them is nobody's, and all else is
/// the loop's.
#[test]
fn only_what_is_on_the_way_to_a_listing_asks_for_a_look() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let out = root.join("a/out");
    std::fs::create_dir_all(&out).unwrap();
    let (mut slots, mut w) = (following(), ByInode::default());
    slots.sync_listing(&mut w, &out, None, None, None, None);
    slots.tell_above();
    let made = EventKind::Create(CreateKind::Folder);
    let gone = EventKind::Remove(RemoveKind::Folder);
    let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::Any));
    let event = |kind, path: &str| Event::new(kind).add_path(root.join(path));
    for (kind, path, heard) in [
        (made, "a/beside", Heard::Beside),
        (renamed, "a/beside", Heard::Beside),
        (made, "a/out/new", Heard::News),
        (made, "elsewhere/new", Heard::News),
        (gone, "a/out", Heard::Look),
        (made, "a/out", Heard::News),
    ] {
        assert_eq!(slots.places.hear(&event(kind, path)), heard, "{path}");
    }
    let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    assert_eq!(slots.places.hear(&lost), Heard::News);
    for (kind, path) in [(renamed, "a/out"), (renamed, "a"), (gone, "a")] {
        slots.look_again(&mut w);
        assert_eq!(slots.places.hear(&event(kind, path)), Heard::Look, "{path}");
    }
}

/// A watcher under which `out` goes just as it is watched whole, and what the
/// watcher's thread is to make of that.
struct GoesMeanwhile {
    out: PathBuf,
    places: Arc<super::above::Above>,
    heard: Vec<Heard>,
}

impl Watches for GoesMeanwhile {
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
        if dir == self.out && mode == RecursiveMode::Recursive {
            let gone = Event::new(EventKind::Remove(RemoveKind::Folder));
            let gone = gone.add_path(self.out.clone());
            self.heard.push(self.places.hear(&gone));
        }
        true
    }

    fn unwatch(&mut self, _: &Path) {}
}

/// A watcher under which `out` is made just before the `left`th call from now,
/// alone or with the folder that holds it, in place of what is there. A program
/// stands in what was, so none of it tells its own end: only the watch of a
/// folder above does, as `notify`'s does, once something is watched next, and
/// never if that watch is let go of before.
struct MadeMeanwhile {
    held: ByInode,
    out: PathBuf,
    with_parent: bool,
    left: Option<usize>,
    /// Each with the folder whose watch tells it.
    untold: Vec<(PathBuf, Event)>,
    places: Arc<super::above::Above>,
    asked: bool,
}

impl MadeMeanwhile {
    fn before_a_call(&mut self) {
        let left = self.left.take();
        self.left = left.and_then(|left| left.checked_sub(1));
        if left == Some(0) {
            self.make();
        }
    }

    fn make(&mut self) {
        let parent = self.out.parent().unwrap().to_path_buf();
        let root = parent.parent().unwrap();
        let (told_in, told_above) = (self.held.hears(&parent), self.held.hears(root));
        let (had_out, had_parent) = (self.out.exists(), parent.exists());
        let remade = if self.with_parent { &parent } else { &self.out };
        if remade.exists() {
            std::fs::rename(remade, remade.with_extension("held")).unwrap();
        }
        std::fs::create_dir_all(&self.out).unwrap();
        let gone = EventKind::Remove(RemoveKind::Folder);
        let made = EventKind::Create(CreateKind::Folder);
        let whole = self.with_parent;
        for (is, by, kind, path) in [
            (told_in && had_out, &*parent, gone, &self.out),
            (told_above && whole && had_parent, root, gone, &parent),
            (told_above && (whole || !had_parent), root, made, &parent),
            (told_in && !whole, &*parent, made, &self.out),
        ] {
            if is {
                let event = Event::new(kind).add_path(path.clone());
                self.untold.push((by.to_path_buf(), event));
            }
        }
    }

    fn tell(&mut self) {
        for (_, event) in self.untold.drain(..) {
            self.asked |= self.places.hear(&event) == Heard::Look;
        }
    }
}

impl Watches for MadeMeanwhile {
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> bool {
        self.before_a_call();
        self.tell();
        self.held.watch(dir, mode)
    }

    fn unwatch(&mut self, dir: &Path) {
        self.before_a_call();
        self.untold.retain(|(by, _)| by != dir);
        self.held.unwatch(dir);
    }
}

/// A look as `out` is made at its `step`th call, or after it where it has fewer,
/// with `gone` gone before it, and a look more if one was asked for. Whether
/// `out` is heard then, and whether the look had that call.
fn heard_when_made_at(
    step: usize,
    gone: Option<&str>,
    with_parent: bool,
    both: bool,
) -> (bool, bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let out = root.join("a/out");
    std::fs::create_dir_all(&out).unwrap();
    let mut slots = following();
    let mut w = MadeMeanwhile {
        held: ByInode::default(),
        out: out.clone(),
        with_parent,
        left: None,
        untold: Vec::new(),
        places: Arc::clone(&slots.places),
        asked: false,
    };
    let right = both.then_some(out.as_path());
    slots.sync_listing(&mut w, &out, None, right, None, None);
    slots.tell_above();
    if let Some(gone) = gone.map(|gone| root.join(gone)) {
        std::fs::rename(&gone, gone.with_extension("old")).unwrap();
    }
    w.left = Some(step);
    slots.look_again(&mut w);
    slots.tell_above();
    let during = w.left.take().is_none();
    if !during {
        w.make();
    }
    w.tell();
    if w.asked {
        slots.look_again(&mut w);
    }
    (w.held.hears(&out), during)
}

/// A folder made at any step of a look, or after it, is watched by that look or
/// asks for the next: one that was there, one that was gone and one gone with
/// the folder that held it, in one column or both.
#[test]
fn a_folder_made_at_any_step_of_a_look_is_followed() {
    for gone in [None, Some("a/out"), Some("a")] {
        for (with_parent, both) in [(false, false), (false, true), (true, false), (true, true)] {
            for step in 0.. {
                let (heard, during) = heard_when_made_at(step, gone, with_parent, both);
                assert!(
                    heard,
                    "{gone:?} gone, with its parent: {with_parent}, both: {both}, step {step}"
                );
                if !during {
                    assert!(step > 2, "premise: a look lets go and watches afresh");
                    break;
                }
            }
        }
    }
}

/// The walk that watches a large tree takes a while: a folder that goes during
/// it, to be made again, is looked at again too, in either column.
#[test]
fn a_folder_that_goes_as_it_is_first_watched_asks_for_a_look() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (before, out) = (root.join("before"), root.join("a/out"));
    std::fs::create_dir(&before).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    for (left, right) in [(&out, None), (&before, Some(out.as_path()))] {
        let mut slots = following();
        let mut w = GoesMeanwhile {
            out: out.clone(),
            places: Arc::clone(&slots.places),
            heard: Vec::new(),
        };
        slots.sync_listing(&mut w, &before, None, None, None, None);
        slots.tell_above();
        slots.sync_listing(&mut w, left, None, right, None, None);
        assert_eq!(w.heard, [Heard::Look], "right: {right:?}");
    }
}
