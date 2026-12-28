//! Who claimed a place, or something in it (#2443): the claims' part of a
//! list's marks, worked out once for all its rows.
//!
//! What a claim covers is filed under the path it starts at, a glob's being its
//! part before the first special character. A place is matched only with what
//! starts on the way up from it, and the folder it is in once for everything in
//! that folder. A row that leads elsewhere so costs a few look-ups, however
//! many claims there are.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::{Cover, Covers, Place};

/// Who claimed something, as far as a mark tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Who<'a> {
    One(&'a str),
    Several,
}

impl Who<'_> {
    fn and(self, other: Self) -> Self {
        if self == other { self } else { Self::Several }
    }
}

/// Everyone in either.
pub(super) fn both<'a>(one: Option<Who<'a>>, other: Option<Who<'a>>) -> Option<Who<'a>> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.and(other)),
        (one, other) => one.or(other),
    }
}

/// A live claim: its agent and what it covers.
pub(super) type Held<'a> = (&'a str, &'a Covers);

/// An agent and one path or glob of its claims.
type Part<'a> = (&'a str, &'a Cover);

const SPECIAL: [char; 4] = ['*', '?', '[', ']'];

/// [`glob::Pattern::matches`], which a test counts ([`matches_in`]).
fn matches(glob: &glob::Pattern, at: &str) -> bool {
    #[cfg(test)]
    MATCHES.set(MATCHES.get() + 1);
    glob.matches(at)
}

#[cfg(test)]
thread_local! {
    static MATCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often `body` matches a glob with a path.
#[cfg(test)]
pub(in crate::app) fn matches_in(body: impl FnOnce()) -> usize {
    let before = MATCHES.get();
    body();
    MATCHES.get() - before
}

/// Whether `glob` is on `at`. That it starts or ends another way than `glob`
/// does outside its special characters is seen for far less than a match costs.
pub(super) fn is_on(glob: &glob::Pattern, at: &Path) -> bool {
    let text = glob.as_str();
    let starts = text.split(SPECIAL).next().unwrap_or_default();
    let ends = text.rsplit(SPECIAL).next().unwrap_or_default();
    // A `**` that is on no folder takes the `/` after it along.
    let ends = ends.trim_start_matches('/');
    at.to_str()
        .is_some_and(|at| at.starts_with(starts) && at.ends_with(ends) && matches(glob, at))
}

/// The folder everything `glob` matches is in.
fn start_of(glob: &glob::Pattern) -> &Path {
    let plain = glob.as_str().split(SPECIAL).next().unwrap_or_default();
    Path::new(match plain.rfind('/') {
        Some(0) => "/",
        Some(end) => &plain[..end],
        None => "",
    })
}

/// `dir` as the start of the path of what is in it.
fn as_start(dir: &Path) -> Option<Rc<str>> {
    let dir = dir.to_str()?;
    let whole = dir.is_empty() || dir.ends_with('/');
    let end = if whole { "" } else { "/" };
    Some(format!("{dir}{end}").into())
}

/// A claim's glob that may match a name in one folder.
struct Near<'a, K = &'a str> {
    /// The agent, or another key.
    of: K,
    glob: &'a glob::Pattern,
    /// What it ends in after its last special character: most names don't, and
    /// that says so for less than a match.
    ends: &'a str,
    /// The folder, as the start of a path the glob matches.
    dir: Rc<str>,
}

impl<K> Near<'_, K> {
    fn is_on(&self, name: &str) -> bool {
        // `ends` may begin in the folder's part.
        let ended = name.ends_with(self.ends) || self.ends.ends_with(name);
        ended && matches(self.glob, &format!("{}{name}", self.dir))
    }
}

/// `glob`, `of`'s, unless what it starts with is not in `dir`.
fn near<'a, K>(of: K, glob: &'a glob::Pattern, dir: &Rc<str>) -> Option<Near<'a, K>> {
    let starts = glob.as_str().split(SPECIAL).next()?;
    let ends = glob.as_str().rsplit(SPECIAL).next()?;
    let in_dir = starts.starts_with(&**dir) || dir.starts_with(starts);
    in_dir.then(|| Near {
        of,
        glob,
        ends,
        dir: Rc::clone(dir),
    })
}

/// The pattern `cover`, a glob, has for names in `dir`, and whether they are
/// their paths in the repository or their real ones. As [`Cover::has`]: where
/// both patterns count they are of one checkout and match the same names.
fn glob_in<'a>(cover: &'a Cover, dir: &Place) -> Option<(&'a glob::Pattern, bool)> {
    let Cover::Glob { root, real, repo } = cover else {
        return None;
    };
    if let (Some((shared, glob)), Some((own, _))) = (repo, &dir.repo)
        && shared == own
    {
        return Some((glob, true));
    }
    let reaches = root.is_none() || *root == dir.root;
    reaches.then_some((real, false))
}

/// The folder `at` is in, of the same checkout.
fn folder_of(at: &Place, dir: &Path) -> Place {
    let up = |path: &Path| path.parent().unwrap_or(Path::new("")).to_path_buf();
    let repo = at.repo.as_ref();
    Place {
        real: dir.to_path_buf(),
        root: at.root.clone(),
        repo: repo.map(|(shared, path)| (shared.clone(), up(path))),
    }
}

/// Paths and globs of claims by where each starts, with what is known of it:
/// the agent, or another key.
struct Starts<'a, K = &'a str> {
    real: HashMap<&'a Path, Vec<(K, &'a Cover)>>,
    /// By the repository, and the path in it.
    repo: HashMap<(&'a Path, &'a Path), Vec<(K, &'a Cover)>>,
}

/// Who is on a folder in any way, and the globs that aren't and may be on a
/// name in it.
struct Around<'a> {
    who: Option<Who<'a>>,
    near: Vec<Near<'a>>,
}

impl<'a, K: Copy> Starts<'a, K> {
    fn new(parts: impl Iterator<Item = (K, &'a Cover)>) -> Self {
        let (mut real, mut repo) = (HashMap::new(), HashMap::new());
        for part in parts {
            let (at, in_repo) = match part.1 {
                Cover::Checkout(root) => (root.as_path(), None),
                Cover::Under(place) => {
                    let own = place.repo.as_ref();
                    let own = own.map(|(shared, path)| (shared.as_path(), path.as_path()));
                    (place.real.as_path(), own)
                }
                Cover::Glob { real, repo, .. } => {
                    let own = repo.as_ref();
                    let own = own.map(|(shared, glob)| (shared.as_path(), start_of(glob)));
                    (start_of(real), own)
                }
            };
            real.entry(at).or_insert_with(Vec::new).push(part);
            if let Some(at) = in_repo {
                repo.entry(at).or_insert_with(Vec::new).push(part);
            }
        }
        Self { real, repo }
    }

    /// What starts at `at` or on the way up from it, and whether it was found
    /// by its path in the repository; what starts there by both comes twice.
    fn above<'s>(&'s self, at: &'s Place) -> impl Iterator<Item = (&'s (K, &'a Cover), bool)> {
        let real = at.real.ancestors().filter_map(|at| self.real.get(at));
        let repo = at.repo.iter().flat_map(|(shared, at)| {
            let up = at.ancestors();
            up.filter_map(|at| self.repo.get(&(shared.as_path(), at)))
        });
        let real = real.flatten().map(|part| (part, false));
        real.chain(repo.flatten().map(|part| (part, true)))
    }

    /// What starts at `at` itself.
    fn at<'s>(&'s self, at: &'s Place) -> impl Iterator<Item = &'s (K, &'a Cover)> {
        let repo = at.repo.as_ref();
        let repo = repo.and_then(|(shared, path)| self.repo.get(&(shared.as_path(), path)));
        let real = self.real.get(at.real.as_path());
        real.into_iter().chain(repo).flatten()
    }

    /// What is on the folder `dir`, some of it twice, and the globs that aren't
    /// and may be on a name in it.
    fn sorted(&self, dir: &Place) -> (Vec<K>, Vec<Near<'a, K>>) {
        let within = Folder::new(dir);
        let (mut on, mut nearby) = (Vec::new(), Vec::new());
        for (&(key, cover), by_repo) in self.above(dir) {
            if cover.has(dir) {
                on.push(key);
            } else {
                nearby.extend(within.near(key, cover, by_repo));
            }
        }
        (on, nearby)
    }
}

/// A folder, and the start of what is in it by its real path and by its path in
/// the repository.
struct Folder<'d> {
    dir: &'d Place,
    real: Option<Rc<str>>,
    repo: Option<Rc<str>>,
}

impl<'d> Folder<'d> {
    fn new(dir: &'d Place) -> Self {
        let repo = dir.repo.as_ref();
        Self {
            dir,
            real: as_start(&dir.real),
            repo: repo.and_then(|(_, at)| as_start(at)),
        }
    }

    /// `cover`, `of`'s, if it is a glob that may be on a name in the folder. It
    /// was found by its path in the repository, or by its real one.
    fn near<'a, K>(&self, of: K, cover: &'a Cover, by_repo: bool) -> Option<Near<'a, K>> {
        let (glob, _) = glob_in(cover, self.dir).filter(|(_, in_repo)| *in_repo == by_repo)?;
        let start = if by_repo { &self.repo } else { &self.real };
        near(of, glob, start.as_ref()?)
    }
}

impl<'a> Starts<'a> {
    fn around(&self, dir: &Place) -> Around<'a> {
        let within = Folder::new(dir);
        let mut it = Around {
            who: None,
            near: Vec::new(),
        };
        for (&(owner, cover), by_repo) in self.above(dir) {
            match it.who {
                Some(Who::Several) => break,
                Some(Who::One(first)) if first == owner => continue,
                _ => {}
            }
            if cover.has(dir) {
                it.who = both(it.who, Some(Who::One(owner)));
            } else {
                it.near.extend(within.near(owner, cover, by_repo));
            }
        }
        it
    }
}

/// Paths and globs, to be asked which of them are on each of many places: a
/// folder's are found once for all in it, so a glob is then matched with a
/// name alone.
pub(super) struct Covering<'a> {
    starts: Starts<'a, usize>,
    /// By the checkout and the folder, what [`Starts::sorted`] says.
    folders: HashMap<Option<PathBuf>, HashMap<PathBuf, Sorted<'a>>>,
}

type Sorted<'a> = (Vec<usize>, Vec<Near<'a, usize>>);

impl<'a> Covering<'a> {
    pub(super) fn new(covers: &[&'a Cover]) -> Self {
        Self {
            starts: Starts::new((0..).zip(covers.iter().copied())),
            folders: HashMap::new(),
        }
    }

    /// Give `add` the number of each that is on `at`, as [`Cover::has`] has it,
    /// some of them twice.
    pub(super) fn on(&mut self, at: &Place, mut add: impl FnMut(usize)) {
        let name = at.real.parent().zip(at.real.file_name());
        // What is on the folder around a checkout may not be on the checkout.
        let Some((dir, name)) = name.filter(|_| !at.is_checkout()) else {
            self.starts.sorted(at).0.into_iter().for_each(add);
            return;
        };
        let folders = self.folders.entry(at.root.clone()).or_default();
        if !folders.contains_key(dir) {
            let sorted = self.starts.sorted(&folder_of(at, dir));
            folders.insert(dir.to_path_buf(), sorted);
        }
        let (on, nearby) = &folders[dir];
        on.iter().copied().for_each(&mut add);
        let here = self.starts.at(at).filter(|(_, cover)| cover.has(at));
        here.for_each(|(key, _)| add(*key));
        // No glob is on a name that isn't UTF-8.
        if let Some(name) = name.to_str() {
            let on = nearby.iter().filter(|near| near.is_on(name));
            on.for_each(|near| add(near.of));
        }
    }
}

/// By a path, everyone with a claim that names something at or under it, or
/// that is on what such a claim names.
struct Within<'a> {
    real: HashMap<&'a Path, Who<'a>>,
    repo: HashMap<(&'a Path, &'a Path), Who<'a>>,
}

/// Put `who` on each of `path`, one path and then those above it. One that has
/// them already passed them up.
fn put_up<'a, K: Hash + Eq>(
    on: &mut HashMap<K, Who<'a>>,
    path: impl Iterator<Item = K>,
    who: Who<'a>,
) {
    for at in path {
        match on.entry(at) {
            Entry::Vacant(at) => {
                at.insert(who);
            }
            Entry::Occupied(mut at) => {
                let all = at.get().and(who);
                if *at.get() == all {
                    break;
                }
                at.insert(all);
            }
        }
    }
}

/// The live claims, for the rows of one list.
pub(super) struct Claims<'a> {
    /// What the claims name themselves.
    pub(super) named: Rc<[Part<'a>]>,
    starts: Starts<'a>,
    /// The folders matched so far, by their checkout.
    folders: HashMap<Option<PathBuf>, HashMap<PathBuf, Around<'a>>>,
    /// Made once a row leads elsewhere.
    within: Option<Within<'a>>,
    /// Whether a glob starts outside any checkout.
    globs_outside: bool,
}

impl<'a> Claims<'a> {
    pub(super) fn new(held: &[Held<'a>]) -> Self {
        let named = held
            .iter()
            .flat_map(|&(owner, covers)| covers.named.iter().map(move |cover| (owner, cover)));
        let mut all = held.iter().flat_map(|(_, covers)| &covers.all);
        let parts = held
            .iter()
            .flat_map(|&(owner, covers)| covers.all.iter().map(move |cover| (owner, cover)));
        Self {
            named: named.collect(),
            starts: Starts::new(parts),
            folders: HashMap::new(),
            within: None,
            globs_outside: all.any(|cover| matches!(cover, Cover::Glob { root: None, .. })),
        }
    }

    /// Everyone whose claim is on `at` in any way, as [`Cover::has`].
    pub(super) fn on(&mut self, at: &Place) -> Option<Who<'a>> {
        let name = at.real.parent().zip(at.real.file_name());
        // What is on the folder around a checkout may not be on the checkout.
        let Some((dir, name)) = name.filter(|_| !at.is_checkout()) else {
            return self.starts.around(at).who;
        };
        let folders = self.folders.entry(at.root.clone()).or_default();
        if !folders.contains_key(dir) {
            let around = self.starts.around(&folder_of(at, dir));
            folders.insert(dir.to_path_buf(), around);
        }
        let around = &folders[dir];
        let mut who = around.who;
        for &(owner, cover) in self.starts.at(at) {
            match who {
                Some(Who::Several) => break,
                Some(Who::One(first)) if first == owner => {}
                _ if cover.has(at) => who = both(who, Some(Who::One(owner))),
                _ => {}
            }
        }
        // No glob is on a name that isn't UTF-8.
        let Some(name) = name.to_str() else {
            return who;
        };
        for near in &around.near {
            match who {
                Some(Who::Several) => break,
                Some(Who::One(owner)) if owner == near.of => {}
                _ if near.is_on(name) => who = both(who, Some(Who::One(near.of))),
                _ => {}
            }
        }
        who
    }

    /// Everyone on what `cover`, `owner`'s, names.
    pub(super) fn on_named(&mut self, (owner, cover): Part<'a>) -> Who<'a> {
        let on = match cover {
            Cover::Under(place) => self.on(place),
            Cover::Checkout(root) => self.on(&Place {
                real: root.clone(),
                root: Some(root.clone()),
                repo: None,
            }),
            Cover::Glob { .. } => None,
        };
        on.map_or(Who::One(owner), |on| on.and(Who::One(owner)))
    }

    /// Everyone on something a claim names that is at or under `at`; `None`
    /// when nothing there is named. A checkout has only what is claimed in it,
    /// not the same file claimed in another.
    pub(super) fn within(&mut self, at: &Place) -> Option<Who<'a>> {
        if self.within.is_none() {
            self.within = Some(self.read_within());
        }
        let within = self.within.as_ref()?;
        let repo = at.repo.as_ref().filter(|_| !at.is_checkout());
        let repo = repo.and_then(|(shared, path)| within.repo.get(&(shared.as_path(), path)));
        let who = both(within.real.get(at.real.as_path()).copied(), repo.copied());
        if repo.is_none() || !self.globs_outside {
            return who;
        }
        self.with_outsiders(at, who)
    }

    /// `who` and, for each file under `at` that a claim names in another
    /// checkout, everyone on it here: a glob from outside any repository is on
    /// it by its real path.
    fn with_outsiders(&mut self, at: &Place, mut who: Option<Who<'a>>) -> Option<Who<'a>> {
        for &(_, cover) in &*Rc::clone(&self.named) {
            if who == Some(Who::Several) {
                break;
            }
            if let Cover::Under(place) = cover
                && let (Some((shared, path)), Some((own, dir))) = (&place.repo, &at.repo)
                && shared == own
                && let Ok(inside) = path.strip_prefix(dir)
            {
                who = both(who, self.on(&at.join(inside)));
            }
        }
        who
    }

    fn read_within(&mut self) -> Within<'a> {
        let mut within = Within {
            real: HashMap::new(),
            repo: HashMap::new(),
        };
        for &(owner, cover) in &*Rc::clone(&self.named) {
            let who = self.on_named((owner, cover));
            let place = match cover {
                Cover::Checkout(root) => {
                    put_up(&mut within.real, root.ancestors(), who);
                    continue;
                }
                Cover::Under(place) => place,
                Cover::Glob { .. } => continue,
            };
            put_up(&mut within.real, place.real.ancestors(), who);
            let Some((shared, path)) = &place.repo else {
                continue;
            };
            // In another checkout only who claimed it by its path in the
            // repository counts. A real path that no claim's can start keeps
            // the others out, and tells one repository's folders from another's.
            let anywhere = Place {
                real: shared.strip_prefix("/").unwrap_or(shared).join(path),
                root: None,
                repo: place.repo.clone(),
            };
            let who = both(Some(Who::One(owner)), self.on(&anywhere));
            let up = path.ancestors().map(|at| (shared.as_path(), at));
            put_up(&mut within.repo, up, who.unwrap_or(Who::One(owner)));
        }
        within
    }
}
