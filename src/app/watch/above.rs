//! Following a listed folder that is removed and made again (#2646).
//!
//! An inotify watch is of the folder itself, not of its path: one made again
//! under the same name has none. Nor is the end of the old one told while a
//! program stands in it, as spyc does in the folder it shows. So the nearest
//! folder above each listing that is there is watched too, alone, and when the
//! listing, or a folder on the way to it, comes or goes there, the worker looks
//! once and watches what is there now ([`Slots::look_again`]). While the listing
//! isn't there, the folder above that one is watched as well: a program that
//! stands in the old listing keeps the folders above it from telling their own
//! end too. Nothing polls, and what else happens above the listing is dropped
//! as it is heard ([`Above::hear`]), so the loop isn't woken for it.
//!
//! A folder further up that is renamed goes unheard, and so does a remake among
//! events inotify dropped: to look after each drop would have a large tree
//! watched again, whose old watches end in as many events, and more be dropped.
//! FSEvents follows a path, so macOS has none of this.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecursiveMode};

use super::{LISTINGS, Slot, Slots, Watches, rewatch};

/// The slots of the folders above the listings, in the order of [`LISTINGS`].
const ABOVES: [[Slot; 2]; 2] = [
    [|s| &mut s.aboves[0], |s| &mut s.aboves[1]],
    [|s| &mut s.aboves[2], |s| &mut s.aboves[3]],
];

/// Whether this system's watches are of the folder rather than its path.
pub(super) const fn needed() -> bool {
    cfg!(target_os = "linux")
}

/// What to do about an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Heard {
    /// It is the loop's.
    News,
    /// It is, and the worker is to look at the listings again.
    Look,
    /// It is of something beside a listing: nobody's.
    Beside,
}

/// What the watcher's thread knows of the folders above the listings.
#[derive(Default)]
pub(super) struct Above {
    places: Mutex<Places>,
    /// A look has been asked for and hasn't begun.
    asked: AtomicBool,
}

#[derive(Default)]
struct Places {
    /// The listings that are followed.
    listed: Vec<PathBuf>,
    /// The folders watched for them alone.
    only: Vec<PathBuf>,
}

impl Above {
    /// What to do about `ev`. A look is asked for once until it begins.
    pub(super) fn hear(&self, ev: &Event) -> Heard {
        if ev.need_rescan() || ev.paths.is_empty() {
            return Heard::News;
        }
        let places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        let comes_or_goes = matches!(
            ev.kind,
            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
        );
        let on_the_way = |path: &PathBuf| places.listed.iter().any(|dir| dir.starts_with(path));
        if comes_or_goes && ev.paths.iter().any(on_the_way) {
            let asked = self.asked.swap(true, Ordering::AcqRel);
            return if asked { Heard::News } else { Heard::Look };
        }
        let beside = |path: &PathBuf| {
            let of = |only: &PathBuf| path == only || path.parent() == Some(only.as_path());
            places.only.iter().any(of) && !places.listed.contains(path)
        };
        if ev.paths.iter().all(beside) {
            return Heard::Beside;
        }
        Heard::News
    }

    fn know(&self, listed: Vec<PathBuf>, only: Vec<PathBuf>) {
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        *places = Places { listed, only };
    }
}

/// The folders to watch for `dir`, in order: the nearest above it that is there
/// and, while `dir` isn't, the one above that first, which tells if the nearest
/// goes.
fn to_watch_above(dir: &Path) -> [Option<&Path>; 2] {
    let nearest = dir.ancestors().skip(1).find(|above| above.is_dir());
    let next = nearest.filter(|_| !dir.is_dir()).and_then(Path::parent);
    [next, nearest]
}

impl Slots {
    /// Watch the folders above each listing, where that is needed.
    pub(super) fn sync_above(&mut self, w: &mut impl Watches) {
        if !self.follows {
            return;
        }
        let listed = self.listed.clone();
        for (nth, slots) in ABOVES.into_iter().enumerate() {
            let wanted = || {
                let dir = listed.get(nth);
                dir.map_or([None; 2], |dir| to_watch_above(dir))
            };
            // One may come or go before the watches are there to tell.
            loop {
                let want = wanted();
                for (slot, dir) in slots.into_iter().zip(want) {
                    self.sync_slot(w, slot, dir, RecursiveMode::NonRecursive);
                }
                if want == wanted() {
                    break;
                }
            }
        }
    }

    /// Tell the watcher's thread which events are nobody's. What a slot or a
    /// config file wants to hear in the same folder is not.
    pub(super) fn tell_above(&self) {
        if !self.follows {
            return;
        }
        let others = [
            &self.listing,
            &self.listing_right,
            &self.git,
            &self.git_right,
            &self.preview,
        ];
        let heard = |dir: &Path| {
            let mut others = others.into_iter().flatten();
            others.any(|held| {
                dir == held.dir
                    || (held.mode == RecursiveMode::Recursive && dir.starts_with(&held.dir))
            })
        };
        let aboves = self.aboves.iter().flatten();
        let only = aboves.map(|held| held.dir.clone());
        let only = only.filter(|dir| !heard(dir) && !self.config.contains(dir));
        self.places.know(self.listed.clone(), only.collect());
    }

    /// Watch the listings afresh, and the folders above them, as one of them has
    /// come or gone. Returns the listings: what changed in them meanwhile went
    /// unheard.
    pub(super) fn look_again(&mut self, w: &mut impl Watches) -> Vec<PathBuf> {
        // What comes from here on asks for the next look.
        self.places.asked.store(false, Ordering::Release);
        let mut dropped = Vec::new();
        for slot in LISTINGS.into_iter().chain(ABOVES.into_iter().flatten()) {
            if let Some(old) = slot(self).take() {
                w.unwatch(&old.dir);
                dropped.push(old.dir);
            }
        }
        self.sync_above(w);
        let listed = self.listed.clone();
        for (slot, dir) in LISTINGS.into_iter().zip(&listed) {
            if dir.is_dir() {
                *slot(self) = self.start_watch(w, dir, RecursiveMode::Recursive);
            }
        }
        // What another slot wants beneath a listing, or in a folder let go of,
        // went with it. The folders above are watched already: to let go of one
        // now would miss a listing made since it was looked for.
        let above = |dir: &Path| {
            let mut aboves = self.aboves.iter().flatten();
            aboves.any(|held| held.dir == dir)
        };
        let config = self.config.iter().map(PathBuf::as_path);
        for kept in self.flat().chain(config) {
            let beneath = listed.iter().any(|dir| kept.starts_with(dir));
            let let_go = dropped.iter().any(|dir| kept == dir);
            let whole = self.recursive().any(|dir| kept.starts_with(dir));
            if (beneath || let_go) && !whole && !above(kept) {
                rewatch(w, kept, RecursiveMode::NonRecursive);
            }
        }
        self.sync_preview(w);
        self.ask_for_a_count();
        listed
    }
}
