//! Who claimed a place, or something in it (#2443): the claims' part of a
//! list's marks, worked out once for all its rows.
//!
//! A path that claims name is filed under itself, and a glob under a piece of its
//! plain text, so a place is matched only with the globs whose piece its path
//! has. What is on a folder is on all in it: each folder and file is looked at
//! once, for what is on it and not on the folder around it. A row or a claimed
//! file so costs a few look-ups, however many claims there are.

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

#[cfg(test)]
thread_local! {
    static OUTSIDER_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often `body` looks at a claimed file for a glob from outside any
/// repository.
#[cfg(test)]
pub(super) fn outsider_looks_in(body: impl FnOnce()) -> usize {
    let before = OUTSIDER_LOOKS.get();
    body();
    OUTSIDER_LOOKS.get() - before
}

/// A glob, with what all it matches starts and ends with. That a path doesn't
/// is seen for far less than a match costs.
pub(super) struct Glob<'a> {
    pattern: &'a glob::Pattern,
    starts: &'a str,
    ends: &'a str,
}

impl<'a> Glob<'a> {
    pub(super) fn new(pattern: &'a glob::Pattern) -> Self {
        let text = pattern.as_str();
        let ends = text.rsplit(SPECIAL).next().unwrap_or_default();
        Self {
            pattern,
            starts: text.split(SPECIAL).next().unwrap_or_default(),
            // A `**` that is on no folder takes the `/` after it along.
            ends: ends.trim_start_matches('/'),
        }
    }

    /// Whether it matches `at` itself.
    pub(super) fn is_on(&self, at: &Path) -> bool {
        at.to_str().is_some_and(|at| {
            at.starts_with(self.starts) && at.ends_with(self.ends) && matches(self.pattern, at)
        })
    }
}

/// Whether `glob` is on `at` or a folder around it.
pub(super) fn is_on_or_above(glob: &glob::Pattern, at: &Path) -> bool {
    let glob = Glob::new(glob);
    let long_enough = |at: &&Path| at.as_os_str().len() >= glob.starts.len();
    let mut up = at.ancestors().take_while(long_enough);
    up.any(|at| glob.is_on(at))
}

/// Whether `cover`, a glob, counts for `at` by the path in the repository or by
/// the real one; `None` when it counts by neither. As [`Cover::has`]: where both
/// count they are of one checkout and match the same names.
fn glob_in(cover: &Cover, at: &Place) -> Option<bool> {
    let Cover::Glob { root, repo, .. } = cover else {
        return None;
    };
    if let (Some((shared, _)), Some((own, _))) = (repo, &at.repo)
        && shared == own
    {
        return Some(true);
    }
    let reaches = root.is_none() || *root == at.root;
    reaches.then_some(false)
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

/// How long the pieces of plain text are that [`Globs`] files by.
const PIECE: usize = 3;

/// How many slots there are for the pieces, as a power of two.
const SLOT_BITS: u32 = 14;

/// The slot of `piece`. Two pieces may share one,
/// which costs a match and changes nothing.
fn slot(piece: &[u8]) -> usize {
    let text = piece
        .iter()
        .fold(0_u32, |all, b| (all << 8) | u32::from(*b));
    (text.wrapping_mul(0x9E37_79B1) >> (u32::BITS - SLOT_BITS)) as usize
}

/// The slots of the pieces of `text`.
fn slots(text: &[u8]) -> impl Iterator<Item = usize> {
    text.windows(PIECE).map(slot)
}

/// The runs of plain text in `glob`: each is in whatever it matches.
fn plain_text(glob: &str) -> Vec<&[u8]> {
    let text = glob.as_bytes();
    let (mut runs, mut from, mut at) = (Vec::new(), 0, 0);
    while at < text.len() {
        let end = at;
        match text[at] {
            b'*' => {
                at += 1;
                if text.get(at) == Some(&b'*') {
                    // `**` takes the `/` after it along.
                    at += 1 + usize::from(text.get(at + 1) == Some(&b'/'));
                }
            }
            b'?' => at += 1,
            b'[' => {
                // The first of the characters may be a `]`.
                let not = usize::from(text.get(at + 1) == Some(&b'!'));
                let rest = text.iter().skip(at + 2 + not);
                let more = rest.take_while(|b| **b != b']').count();
                at += 3 + not + more;
            }
            _ => {
                at += 1;
                continue;
            }
        }
        runs.push(&text[from..end]);
        from = at;
    }
    runs.push(text.get(from..).unwrap_or_default());
    runs
}

/// Globs, each filed under one piece of its plain text, the one that the fewest
/// of them have. A path without the piece isn't matched with the glob.
struct Globs<'a> {
    /// Each with the number of its cover.
    all: Vec<(usize, Glob<'a>)>,
    /// By a piece's slot, places in `all`.
    by_piece: Vec<Vec<usize>>,
    /// Those with no plain text as long as a piece.
    anywhere: Vec<usize>,
}

impl<'a> Globs<'a> {
    fn new(patterns: impl Iterator<Item = (usize, &'a glob::Pattern)>) -> Self {
        let all: Vec<_> = patterns.map(|(n, glob)| (n, Glob::new(glob))).collect();
        let pieces = |glob: &Glob<'a>| -> Vec<usize> {
            let runs = plain_text(glob.pattern.as_str());
            runs.into_iter().flat_map(slots).collect()
        };
        let pieces: Vec<Vec<usize>> = all.iter().map(|(_, glob)| pieces(glob)).collect();
        let mut having = vec![0_usize; 1 << SLOT_BITS];
        pieces.iter().flatten().for_each(|slot| having[*slot] += 1);
        let (mut by_piece, mut anywhere) = (vec![Vec::new(); 1 << SLOT_BITS], Vec::new());
        for (n, pieces) in pieces.iter().enumerate() {
            // The last of those as rare: the first are of folders many paths
            // are in.
            match pieces.iter().rev().min_by_key(|slot| having[**slot]) {
                Some(slot) => by_piece[*slot].push(n),
                None => anywhere.push(n),
            }
        }
        Self {
            all,
            by_piece,
            anywhere,
        }
    }

    /// Those that may be on `at` or on what is in it: `above`, which may be on
    /// what is in its folder, and those filed under a piece `at` has and the
    /// folder hasn't.
    fn near(&self, at: &Path, above: Option<&[usize]>) -> Vec<usize> {
        let mut near = above.unwrap_or(&self.anywhere).to_vec();
        let text = at.as_os_str().as_encoded_bytes();
        let folder = at.parent().filter(|_| above.is_some());
        let known = folder.map_or(0, |dir| dir.as_os_str().len());
        // A piece may start in the folder's part.
        let from = known.saturating_sub(PIECE - 1);
        for (n, slot) in slots(text).enumerate().skip(from) {
            let found = &self.by_piece[slot];
            if !found.is_empty() && !slots(text).take(n).any(|seen| seen == slot) {
                near.extend(found);
            }
        }
        near
    }
}

/// What is on one place.
struct On {
    /// The folder it is in.
    up: Option<usize>,
    /// The covers on it that aren't on that folder.
    here: Vec<usize>,
    /// The globs that aren't on it and may be on something in it, by its real
    /// path and by its path in the repository.
    real: Vec<usize>,
    repo: Vec<usize>,
}

/// The checkout and the repository of a place.
type Whereabouts = (Option<PathBuf>, Option<PathBuf>);

/// Paths and globs, to be asked which of them are on each of many places. Each
/// place and each folder around one is looked at once, for what is on it alone.
pub(super) struct Covering<'a> {
    covers: Vec<&'a Cover>,
    /// The paths and checkouts, by their real path.
    real: HashMap<&'a Path, Vec<usize>>,
    /// The paths by the repository, and the path in it.
    repo: HashMap<(&'a Path, &'a Path), Vec<usize>>,
    real_globs: Globs<'a>,
    repo_globs: Globs<'a>,
    /// The places looked at.
    places: Vec<On>,
    /// By where they are and their real path, their number in `places`.
    known: HashMap<Whereabouts, HashMap<PathBuf, usize>>,
}

impl<'a> Covering<'a> {
    pub(super) fn new(covers: &[&'a Cover]) -> Self {
        let (mut real, mut repo) = (HashMap::new(), HashMap::new());
        let (mut real_globs, mut repo_globs) = (Vec::new(), Vec::new());
        for (n, &cover) in covers.iter().enumerate() {
            match cover {
                Cover::Checkout(root) => real.entry(&**root).or_insert_with(Vec::new).push(n),
                Cover::Under(place) => {
                    real.entry(&*place.real).or_insert_with(Vec::new).push(n);
                    if let Some((shared, path)) = &place.repo {
                        let at = (&**shared, &**path);
                        repo.entry(at).or_insert_with(Vec::new).push(n);
                    }
                }
                Cover::Glob { real, repo, .. } => {
                    real_globs.push((n, real));
                    repo_globs.extend(repo.iter().map(|(_, glob)| (n, glob)));
                }
            }
        }
        Self {
            covers: covers.to_vec(),
            real,
            repo,
            real_globs: Globs::new(real_globs.into_iter()),
            repo_globs: Globs::new(repo_globs.into_iter()),
            places: Vec::new(),
            known: HashMap::new(),
        }
    }

    /// Give `add` the number of each that is on `at`, as [`Cover::has`] has it,
    /// some of them twice.
    pub(super) fn on(&mut self, at: &Place, mut add: impl FnMut(usize)) {
        let mut next = Some(self.look(at));
        while let Some(place) = next {
            let on = &self.places[place];
            on.here.iter().copied().for_each(&mut add);
            next = on.up;
        }
    }

    /// The number of `at` in `places`, looked at if it wasn't.
    fn look(&mut self, at: &Place) -> usize {
        // Which checkout a claim's path or glob is on is that of the place, not
        // of the folder around it, so a folder is looked at for each.
        let shared = at.repo.as_ref().map(|(shared, _)| shared.clone());
        let whereabouts = (at.root.clone(), shared);
        let known = self.known.get(&whereabouts);
        if let Some(place) = known.and_then(|known| known.get(&at.real)) {
            return *place;
        }
        let up = at.real.parent().map(|dir| self.look(&folder_of(at, dir)));
        let on = self.look_in(at, up);
        self.places.push(on);
        let place = self.places.len() - 1;
        let known = self.known.entry(whereabouts).or_default();
        known.insert(at.real.clone(), place);
        place
    }

    /// What is on `at`, in the folder numbered `up`.
    fn look_in(&self, at: &Place, up: Option<usize>) -> On {
        let paths = self.real.get(&*at.real).into_iter();
        let repo = at.repo.as_ref();
        let in_repo = repo.and_then(|(shared, path)| self.repo.get(&(&**shared, &**path)));
        let paths = paths.chain(in_repo).flatten().copied();
        let mut here: Vec<usize> = paths.filter(|n| self.covers[*n].has(at)).collect();
        let above = up.map(|up| &self.places[up]);
        let mut near = |globs: &Globs<'a>, path: &Path, above: Option<&[usize]>, by_repo| {
            let mut near = globs.near(path, above);
            near.retain(|n| {
                let (cover, glob) = &globs.all[*n];
                let counts = glob_in(self.covers[*cover], at).is_some_and(|by| by == by_repo);
                let is_on = counts && glob.is_on(path);
                here.extend(is_on.then_some(*cover));
                counts && !is_on
            });
            near
        };
        let real = above.map(|up| &*up.real);
        let real = near(&self.real_globs, &at.real, real, false);
        let in_repo = above.map(|up| &*up.repo);
        let repo = repo.map(|(_, path)| near(&self.repo_globs, path, in_repo, true));
        On {
            up,
            here,
            real,
            repo: repo.unwrap_or_default(),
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
    /// What they cover, each path and glob once.
    covering: Covering<'a>,
    /// Who claimed each of those.
    whose: Vec<Who<'a>>,
    /// Made once a row leads elsewhere.
    within: Option<Within<'a>>,
    /// Whether a glob starts outside any checkout.
    globs_outside: bool,
    /// What [`Self::with_outsiders`] found by each folder, so links to one
    /// folder look at the claimed files once (#2738).
    outsiders: HashMap<Place, Option<Who<'a>>>,
}

impl<'a> Claims<'a> {
    pub(super) fn new(held: &[Held<'a>]) -> Self {
        let named = held
            .iter()
            .flat_map(|&(owner, covers)| covers.named.iter().map(move |cover| (owner, cover)));
        let (mut covers, mut whose) = (Vec::new(), Vec::<Who<'a>>::new());
        let mut known = HashMap::new();
        for &(owner, claimed) in held {
            for cover in &claimed.all {
                let n = *known.entry(cover).or_insert(covers.len());
                if let Some(who) = whose.get_mut(n) {
                    *who = who.and(Who::One(owner));
                } else {
                    covers.push(cover);
                    whose.push(Who::One(owner));
                }
            }
        }
        Self {
            named: named.collect(),
            covering: Covering::new(&covers),
            whose,
            within: None,
            outsiders: HashMap::new(),
            globs_outside: covers
                .iter()
                .any(|cover| matches!(cover, Cover::Glob { root: None, .. })),
        }
    }

    /// Everyone whose claim is on `at` in any way, as [`Cover::has`].
    pub(super) fn on(&mut self, at: &Place) -> Option<Who<'a>> {
        let (mut who, whose) = (None, &self.whose);
        self.covering
            .on(at, |cover| who = both(who, Some(whose[cover])));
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
        let outsiders = if let Some(known) = self.outsiders.get(at).copied() {
            known
        } else {
            let found = self.with_outsiders(at, None);
            self.outsiders.insert(at.clone(), found);
            found
        };
        both(who, outsiders)
    }

    /// `who` and, for each file under `at` that a claim names in another
    /// checkout, everyone on it here: a glob from outside any repository is on
    /// it by its real path.
    fn with_outsiders(&mut self, at: &Place, mut who: Option<Who<'a>>) -> Option<Who<'a>> {
        for &(_, cover) in &*Rc::clone(&self.named) {
            #[cfg(test)]
            OUTSIDER_LOOKS.set(OUTSIDER_LOOKS.get() + 1);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The plain text of a glob is in all it matches, whatever its brackets
    /// hold, and `**` may take a `/` along.
    #[test]
    fn a_globs_plain_text_is_in_all_it_matches() {
        for (glob, text, on) in [
            ("src/a.rs", vec!["src/a.rs"], "src/a.rs"),
            ("src/**/a.rs", vec!["src/", "a.rs"], "src/a.rs"),
            ("**/**/own*", vec!["own"], "own1"),
            ("src/**", vec!["src/"], "src/a"),
            ("a?c*d", vec!["a", "c", "d"], "abc-d"),
            ("[[]id[]]/x", vec!["id", "/x"], "[id]/x"),
            ("[]a]bcd", vec!["bcd"], "]bcd"),
            ("[!]]bcd", vec!["bcd"], "abcd"),
            ("[!a]é]", vec!["é]"], "bé]"),
        ] {
            let mut runs = plain_text(glob);
            runs.retain(|run| !run.is_empty());
            let want: Vec<&[u8]> = text.iter().map(|run| run.as_bytes()).collect();
            assert_eq!(runs, want, "{glob}");
            assert!(glob::Pattern::new(glob).unwrap().matches(on), "{glob}");
            for run in text {
                assert!(on.contains(run), "{glob}: {run} in {on}");
            }
        }
    }
}
