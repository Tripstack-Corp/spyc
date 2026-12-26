//! Which rows of a list have a claimed file's mark (#2443), `=` or `#`, drawn
//! by `ui/list_view.rs`.
//!
//! A row is marked by a claim that names it, names something in it, or names
//! the folder shown. A claim on a folder around that one, or by a glob, marks
//! none, but once a claim names a row, whoever else claimed it by either
//! counts, so `#` is on a file the status bar names several agents for. In a
//! folder claimed as a whole a glob counts only for a row that is also named:
//! globs matched on every row of a large one would hold the loop up.
//!
//! The marks are worked out from the claims to the rows, a claim's path giving
//! the one name it has in the folder shown, so a large folder costs a look-up
//! for each row ([`App::settle_claim_marks`], before a frame, once the rows,
//! the claims or their agents have changed). A row that is a link or another
//! checkout isn't where its name says, so a worker reads where those are
//! ([`Elsewhere`]). A checkout's own folder is marked for what is claimed in
//! it, not for the same file claimed in another worktree, which would mark
//! every worktree at once.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::{ClaimedFiles, Cover, Covers, Looked, Place, real};
use crate::app::landing::spawn_worker;
use crate::app::state::{ProjectId, Side};
use crate::app::{App, EntryKind, RowData, View, Wake};
use crate::ui::list_view::ClaimMark;

/// The rows of a column that are not where their names say.
#[derive(Default)]
pub(super) struct Elsewhere {
    /// The rows last seen, by project, folder and generation.
    rows: Option<(ProjectId, PathBuf, u64)>,
    /// The folders and links among them, which the last look was at.
    asked: Vec<PathBuf>,
    /// Which look that was, so an older one that lands late is dropped.
    look: u64,
    landed: bool,
    /// Those that lead elsewhere. Until a look at the same folder lands, what
    /// the last one found.
    places: HashMap<PathBuf, Place>,
}

impl Elsewhere {
    /// Look again once anything is claimed.
    pub(super) fn forget(&mut self) {
        self.rows = None;
    }

    /// Whether the last look has landed.
    #[cfg(test)]
    pub(super) const fn is_known(&self) -> bool {
        self.rows.is_none() || self.landed
    }
}

/// Where each of `paths` is that is a link or another checkout.
fn read_elsewhere(paths: &[PathBuf]) -> HashMap<PathBuf, Place> {
    let leads = |path: &PathBuf| path.is_symlink() || path.join(".git").exists();
    let found = paths.iter().filter(|path| leads(path));
    found
        .map(|path| (path.clone(), Place::read(real(path))))
        .collect()
}

/// Who claimed something, as far as a mark tells.
#[derive(Clone, Copy)]
enum Who<'a> {
    One(&'a str),
    Several,
}

impl<'a> Who<'a> {
    fn and(self, owner: &'a str) -> Self {
        match self {
            Self::One(first) if first == owner => self,
            _ => Self::Several,
        }
    }

    const fn mark(self) -> ClaimMark {
        match self {
            Self::One(_) => ClaimMark::One,
            Self::Several => ClaimMark::Several,
        }
    }
}

fn add<'a>(who: &mut Option<Who<'a>>, owner: &'a str) {
    *who = Some(who.map_or(Who::One(owner), |who| who.and(owner)));
}

/// Everyone in either.
fn both<'a>(one: Option<Who<'a>>, other: Option<Who<'a>>) -> Option<Who<'a>> {
    match (one, other) {
        (Some(Who::One(first)), Some(who)) | (Some(who), Some(Who::One(first))) => {
            Some(who.and(first))
        }
        (one, other) => one.or(other),
    }
}

/// `dir` as the start of the path of what is in it.
fn as_start(dir: &Path) -> Option<String> {
    let dir = dir.to_str()?;
    let whole = dir.is_empty() || dir.ends_with('/');
    let end = if whole { "" } else { "/" };
    Some(format!("{dir}{end}"))
}

/// A claim's glob that may match a name in one folder.
struct Near<'a> {
    owner: &'a str,
    glob: &'a glob::Pattern,
    /// What it ends in after its last special character: most names don't, and
    /// that says so for less than a match.
    ends: &'a str,
    /// The folder, as the start of a path the glob matches.
    dir: Rc<str>,
}

impl Near<'_> {
    fn is_on(&self, name: &str) -> bool {
        // `ends` may begin in the folder's part.
        let ended = name.ends_with(self.ends) || self.ends.ends_with(name);
        ended && self.glob.matches(&format!("{}{name}", self.dir))
    }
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

/// `glob`, `owner`'s, unless what it starts with is not in `dir`.
fn near<'a>(owner: &'a str, glob: &'a glob::Pattern, dir: &Rc<str>) -> Option<Near<'a>> {
    let special = ['*', '?', '[', ']'];
    let starts = glob.as_str().split(special).next()?;
    let ends = glob.as_str().rsplit(special).next()?;
    let in_dir = starts.starts_with(&**dir) || dir.starts_with(starts);
    in_dir.then(|| Near {
        owner,
        glob,
        ends,
        dir: Rc::clone(dir),
    })
}

/// The name in `dir` that `path`, somewhere below it, is at or under.
fn name_under<'a>(path: &'a Path, dir: &Path) -> Option<&'a OsStr> {
    path.strip_prefix(dir).ok()?.iter().next()
}

/// A live claim: its agent and what it covers.
type Held<'a> = (&'a str, &'a Covers);

/// Who claims the rows of one folder.
struct InFolder<'a> {
    claims: &'a [Held<'a>],
    dir: &'a Place,
    /// By a row's name, who claimed it or something in it.
    names: HashMap<&'a OsStr, Who<'a>>,
    /// Who named the folder itself, and so every row.
    whole: Option<Who<'a>>,
    /// Who claimed the folder in any way, a glob or a folder around it too.
    around: Option<Who<'a>>,
    /// The globs that aren't on the folder and may be on a name in it.
    near: Vec<Near<'a>>,
}

impl<'a> InFolder<'a> {
    fn new(claims: &'a [Held<'a>], dir: &'a Place) -> Self {
        let mut it = Self {
            claims,
            dir,
            names: HashMap::new(),
            whole: None,
            around: None,
            near: Vec::new(),
        };
        let real: Option<Rc<str>> = as_start(&dir.real).map(Rc::from);
        let in_repo = dir.repo.as_ref().and_then(|(_, at)| as_start(at));
        let in_repo: Option<Rc<str>> = in_repo.map(Rc::from);
        for &(owner, covers) in claims {
            for cover in &covers.named {
                it.name(owner, cover);
            }
            if covers.all.iter().any(|cover| cover.has(dir)) {
                add(&mut it.around, owner);
                continue;
            }
            let globs = covers.all.iter().filter_map(|cover| {
                let (glob, by_repo) = glob_in(cover, dir)?;
                let start = if by_repo { &in_repo } else { &real };
                near(owner, glob, start.as_ref()?)
            });
            it.near.extend(globs);
        }
        it
    }

    fn name(&mut self, owner: &'a str, cover: &'a Cover) {
        let mut at = |path: &'a Path, dir: &Path| {
            if path == dir {
                add(&mut self.whole, owner);
            } else if let Some(name) = name_under(path, dir) {
                let who = self.names.entry(name);
                who.and_modify(|who| *who = who.and(owner))
                    .or_insert(Who::One(owner));
            }
        };
        match cover {
            Cover::Checkout(root) => at(root, &self.dir.real),
            Cover::Under(claimed) => {
                at(&claimed.real, &self.dir.real);
                if let (Some((shared, path)), Some((own, dir))) = (&claimed.repo, &self.dir.repo)
                    && shared == own
                {
                    at(path, dir);
                }
            }
            Cover::Glob { .. } => {}
        }
    }

    /// Who claimed the row `name`, where its name says it is.
    fn row(&self, name: &OsStr) -> Option<Who<'a>> {
        let Some(&named) = self.names.get(name) else {
            // `around` holds everyone `whole` does.
            return self.whole.and(self.around);
        };
        let mut who = both(Some(named), self.around)?;
        let name = name.to_str().unwrap_or_default();
        for near in &self.near {
            match who {
                Who::Several => break,
                Who::One(owner) if owner == near.owner => {}
                Who::One(_) if near.is_on(name) => who = Who::Several,
                Who::One(_) => {}
            }
        }
        Some(who)
    }

    /// Who claimed `at`, which a link or another checkout's folder leads to.
    fn elsewhere(&self, at: &Place) -> Option<Who<'a>> {
        let checkout = at.whole_checkout().is_some();
        let named = |cover: &Cover| match cover {
            Cover::Checkout(root) => root.starts_with(&at.real),
            Cover::Under(claimed) => {
                let in_repo = || match (&claimed.repo, &at.repo) {
                    (Some((shared, path)), Some((own, dir))) => {
                        shared == own && path.starts_with(dir)
                    }
                    _ => false,
                };
                claimed.real.starts_with(&at.real) || !checkout && in_repo()
            }
            Cover::Glob { .. } => false,
        };
        let mut who = None;
        for &(owner, covers) in self.claims {
            if covers.named.iter().any(named) {
                add(&mut who, owner);
            }
        }
        who.map(|who| self.and_all_on(who, at))
    }

    /// `who`, with everyone else whose claim is on `at` in any way.
    fn and_all_on(&self, mut who: Who<'a>, at: &Place) -> Who<'a> {
        for &(owner, covers) in self.claims {
            match who {
                Who::Several => break,
                Who::One(first) if first == owner => {}
                Who::One(_) if covers.all.iter().any(|cover| cover.has(at)) => {
                    who = who.and(owner);
                }
                Who::One(_) => {}
            }
        }
        who
    }
}

/// The mark of each of `rows`, in the folder at `dir`; none at all, rather than
/// a blank for each, when no row has one.
fn marks(
    claims: &[Held<'_>],
    dir: &Place,
    elsewhere: &HashMap<PathBuf, Place>,
    rows: &[RowData],
) -> Vec<Option<ClaimMark>> {
    let folder = InFolder::new(claims, dir);
    if folder.names.is_empty() && folder.whole.is_none() && elsewhere.is_empty() {
        return Vec::new();
    }
    let mark = |row: &RowData| {
        let name = row.path.file_name()?;
        let leads = elsewhere.get(&row.path);
        // A claim on the folder around another checkout isn't on it.
        let here = match leads {
            Some(at) if row.kind == EntryKind::Dir && at.whole_checkout().is_some() => None,
            _ => folder.row(name),
        };
        let there = leads.and_then(|at| folder.elsewhere(at));
        both(here, there).map(Who::mark)
    };
    let marks: Vec<Option<ClaimMark>> = rows.iter().map(mark).collect();
    if marks.iter().any(Option::is_some) {
        marks
    } else {
        Vec::new()
    }
}

/// The marks of a column's rows, and what they were worked out from.
#[derive(Default)]
pub(in crate::app) struct ClaimMarks {
    key: Option<Key>,
    /// One for each row, or none when no row has a mark.
    rows: Vec<Option<ClaimMark>>,
}

#[derive(PartialEq, Eq)]
struct Key {
    dir: PathBuf,
    generation: u64,
    /// [`ClaimedFiles::changes`].
    changes: u64,
    /// Which claims' agents are still there: one ends without a change to the
    /// registry.
    live: Vec<bool>,
}

impl ClaimMarks {
    pub(in crate::app) fn rows(&self) -> &[Option<ClaimMark>] {
        &self.rows
    }
}

impl ClaimedFiles {
    /// Take the look `look` at the rows of `side`. An older one is dropped.
    pub(super) fn found_elsewhere(
        &mut self,
        side: Side,
        look: u64,
        places: HashMap<PathBuf, Place>,
    ) {
        let known = &mut self.elsewhere[side as usize];
        if known.look == look {
            (known.landed, known.places) = (true, places);
        }
    }
}

impl App {
    /// Start a look at the folders and links of each open column whose rows
    /// have changed, for those that lead elsewhere.
    pub(super) fn look_elsewhere(&mut self) {
        for side in self.state.active_sides() {
            let c = self.state.col(side);
            let known = &mut self.view.claimed_files.elsewhere[side as usize];
            let (project, dir) = (self.state.active, &c.listing.dir);
            let same_folder = |(p, d, _): &(ProjectId, PathBuf, u64)| *p == project && d == dir;
            let was_here = known.rows.as_ref().is_some_and(same_folder);
            let seen = known.rows.as_ref().map(|(.., generation)| *generation);
            if was_here && seen == Some(c.list_generation) {
                continue;
            }
            known.rows = Some((project, dir.clone(), c.list_generation));
            if !was_here {
                known.places.clear();
            }
            let may_lead = |row: &&RowData| {
                c.view == View::Dir && matches!(row.kind, EntryKind::Dir | EntryKind::Symlink)
            };
            let paths = || c.rows.iter().filter(may_lead).map(|row| &row.path);
            if was_here && paths().eq(&known.asked) {
                continue;
            }
            known.asked = paths().cloned().collect();
            known.look += 1;
            known.landed = known.asked.is_empty();
            if known.landed {
                known.places.clear();
                continue;
            }
            let (look, asked) = (known.look, known.asked.clone());
            spawn_worker(
                self.runtime
                    .claim_looks
                    .sender(self.runtime.pane_wake_tx.clone(), Wake::ClaimLooks),
                move || Looked::Elsewhere(side, look, read_elsewhere(&asked)),
                move |_| Looked::Elsewhere(side, look, HashMap::new()),
            );
        }
    }

    /// Settle the marks of `side`'s rows, for the frame about to be drawn.
    pub(in crate::app) fn settle_claim_marks(&mut self, side: Side) {
        let files = &self.view.claimed_files;
        let c = self.state.get_col(side);
        let c = c.filter(|c| c.view == View::Dir && !files.claims.is_empty());
        let Some(c) = c else {
            self.view.project_mut().claim_marks[side as usize] = ClaimMarks::default();
            return;
        };
        let live = files
            .claims
            .iter()
            .map(|known| self.claimers_tab(&known.claim).is_some());
        let key = Key {
            dir: c.listing.dir.clone(),
            generation: c.list_generation,
            changes: files.changes,
            live: live.collect(),
        };
        if self.view.project().claim_marks[side as usize].key.as_ref() == Some(&key) {
            return;
        }
        let held = files
            .claims
            .iter()
            .zip(&key.live)
            .filter(|(_, live)| **live);
        let held: Vec<Held<'_>> = held
            .map(|(known, _)| (known.claim.owner.as_str(), &known.covers))
            .collect();
        let rows = match files.places.get(&key.dir) {
            Some(Some(dir)) if !held.is_empty() => {
                marks(&held, dir, &files.elsewhere[side as usize].places, &c.rows)
            }
            _ => Vec::new(),
        };
        let key = Some(key);
        self.view.project_mut().claim_marks[side as usize] = ClaimMarks { key, rows };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(dir: &Path, n: usize) -> Vec<RowData> {
        let row = |n| {
            let name = format!("file-{n:05}.rs");
            RowData {
                path: dir.join(&name),
                display: name,
                kind: EntryKind::File,
                deleted: false,
                entry_id: None,
            }
        };
        (0..n).map(row).collect()
    }

    fn place(at: &str) -> Place {
        Place {
            real: Path::new("/r").join(at),
            root: Some("/r".into()),
            repo: Some(("/r/.git".into(), at.into())),
        }
    }

    fn glob(at: &str) -> Cover {
        super::super::glob_cover(&place(""), Path::new(at)).unwrap()
    }

    /// A look at the rows that another has followed since is dropped.
    #[test]
    fn a_late_look_is_dropped() {
        let mut files = ClaimedFiles::default();
        files.elsewhere[Side::Left as usize].look = 2;
        let found = |name: &str| HashMap::from([(PathBuf::from(name), place(name))]);
        files.found_elsewhere(Side::Left, 2, found("new"));
        files.found_elsewhere(Side::Left, 1, found("old"));
        let known = &files.elsewhere[Side::Left as usize];
        assert!(known.places.contains_key(Path::new("new")));
    }

    /// `src/*.rs`, claimed in another worktree, of the same repository or not.
    fn elsewhere_glob(same_repo: bool) -> Cover {
        let shared = if same_repo { "/r/.git" } else { "/w/.git" };
        let other = Place {
            real: "/w".into(),
            root: Some("/w".into()),
            repo: Some((shared.into(), "".into())),
        };
        super::super::glob_cover(&other, Path::new("src/*.rs")).unwrap()
    }

    /// Everyone on a file counts once a claim names it, a glob's and a folder's
    /// around it too, and neither marks a row alone.
    #[test]
    fn a_wide_claim_counts_beside_one_that_names_the_file() {
        let dir = place("src");
        let rows = rows(&dir.real, 3);
        let name = |at: &str| Covers {
            all: vec![Cover::Under(place(at))],
            named: vec![Cover::Under(place(at))],
        };
        let wide = |cover: Cover| Covers {
            all: vec![cover],
            named: Vec::new(),
        };
        let (one, two) = (Some(ClaimMark::One), Some(ClaimMark::Several));
        let file = name("src/file-00001.rs");
        for (other, want) in [
            (wide(glob("src/*.rs")), vec![None, two, None]),
            (wide(glob("src/*2.rs")), vec![None, one, None]),
            (wide(glob("s*")), vec![None, two, None]),
            (wide(glob("*/file-00001.rs")), vec![None, two, None]),
            (wide(glob("s?c/file-00001.rs")), vec![None, two, None]),
            (wide(glob("src/file-0000[0-1]*")), vec![None, two, None]),
            (wide(glob("src/file-0000[!1]*")), vec![None, one, None]),
            (wide(glob("doc/*.rs")), vec![None, one, None]),
            (wide(glob("src/file-00001.rs/*")), vec![None, one, None]),
            (wide(elsewhere_glob(true)), vec![None, two, None]),
            (wide(elsewhere_glob(false)), vec![None, one, None]),
            (wide(Cover::Checkout("/r".into())), vec![None, two, None]),
            (name("src"), vec![one, two, one]),
            (name(""), vec![None, two, None]),
        ] {
            let held = [("a", &file), ("b", &other)];
            let got = marks(&held, &dir, &HashMap::new(), &rows);
            assert_eq!(got, want, "{other:?}");
            let alone = marks(&[("a", &file), ("a", &other)], &dir, &HashMap::new(), &rows);
            assert_eq!(alone[1], one, "one agent's: {other:?}");
        }
    }
}
