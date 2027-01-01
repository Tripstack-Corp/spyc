//! Which rows of a list have a claimed file's mark (#2443), `=` or `#`, drawn
//! by `ui/list_view.rs`.
//!
//! A row is marked by a claim that names it, names something in it, or names
//! the folder shown. A claim on a folder around that one, or by a glob, marks
//! none, but once a claim names a row, whoever else claimed it by either
//! counts, so `#` is on a file the status bar names several agents for, and on
//! every folder over one. In a folder claimed as a whole a glob counts only for a
//! row that is also named: globs matched on every row of a large one would hold
//! the loop up. Who is on what is `who`'s.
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
use std::sync::Arc;

use super::who::{Claims, Held, Who, both};
use super::{ClaimedFiles, Cover, Looked, Place, real};
use crate::app::landing::spawn_worker;
use crate::app::state::{Commander, ProjectId, Side};
use crate::app::{App, EntryKind, RowData, View, Wake};
use crate::ui::list_view::ClaimMark;

/// The rows of a column that are not where their names say.
#[derive(Default)]
pub(super) struct Elsewhere {
    /// The rows last seen, by project, folder and generation.
    rows: Option<(ProjectId, PathBuf, u64)>,
    /// The folders and links among them, which the last look was at.
    asked: Arc<Vec<PathBuf>>,
    /// Which look that was, so an older one that lands late is dropped.
    look: u64,
    landed: bool,
    /// No look at this folder has landed since the column showed another. The
    /// marks may be of what was found here before that.
    is_new: bool,
    /// Those that lead elsewhere. Until a look at the same folder lands, what
    /// the last one found.
    pub(super) places: HashMap<PathBuf, Place>,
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

impl Who<'_> {
    const fn mark(self) -> ClaimMark {
        match self {
            Self::One(_) => ClaimMark::One,
            Self::Several => ClaimMark::Several,
        }
    }
}

/// Who claims the rows of one folder.
struct InFolder<'a> {
    /// By a row's name, everyone on it once it or something in it is named.
    names: HashMap<&'a OsStr, Who<'a>>,
    /// Everyone on the folder, once a claim names that, and so every row.
    whole: Option<Who<'a>>,
}

impl<'a> InFolder<'a> {
    fn new(claims: &mut Claims<'a>, dir: &Place) -> Self {
        let mut names: HashMap<&OsStr, Who<'_>> = HashMap::new();
        let mut whole = None;
        // `at` is what a claim names, below `dir`.
        let mut add = |at: &'a Path, who: Who<'a>| match at.iter().next() {
            Some(name) => {
                let known = names.get(name).copied();
                names.extend(both(known, Some(who)).map(|who| (name, who)));
            }
            None => whole = both(whole, Some(who)),
        };
        for &(owner, cover) in &*Rc::clone(&claims.named) {
            let (real, place) = match cover {
                Cover::Checkout(root) => (root, None),
                Cover::Under(place) => (&place.real, Some(place)),
                Cover::Glob { .. } => continue,
            };
            if let Ok(at) = real.strip_prefix(&dir.real) {
                add(at, claims.on_named((owner, cover)));
            }
            // The same file of another checkout, by its path in the repository.
            let other = place.filter(|place| place.root != dir.root);
            if let Some((shared, path)) = other.and_then(|place| place.repo.as_ref())
                && let Some((own, start)) = &dir.repo
                && shared == own
                && let Ok(at) = path.strip_prefix(start)
            {
                let who = both(Some(Who::One(owner)), claims.on(&dir.join(at)));
                add(at, who.unwrap_or(Who::One(owner)));
            }
        }
        let around = claims.on(dir);
        for who in names.values_mut() {
            *who = both(Some(*who), around).unwrap_or(*who);
        }
        let whole = whole.and_then(|who| both(Some(who), around));
        Self { names, whole }
    }

    /// Everyone on the row `name`, where its name says it is, once it is
    /// marked.
    fn row(&self, name: &OsStr) -> Option<Who<'a>> {
        self.names.get(name).copied().or(self.whole)
    }
}

/// Everyone on each of `rows`, in the folder at `dir`; none at all, rather than
/// a blank for each, when nobody is on any. A row is marked by it, and `inside`
/// names the agents by it.
pub(super) fn who_on<'a>(
    held: &[Held<'a>],
    dir: &Place,
    elsewhere: &HashMap<PathBuf, Place>,
    rows: &[RowData],
) -> Vec<Option<Who<'a>>> {
    let mut claims = Claims::new(held);
    let folder = InFolder::new(&mut claims, dir);
    if folder.names.is_empty() && folder.whole.is_none() && elsewhere.is_empty() {
        return Vec::new();
    }
    let mut who = |row: &RowData| {
        let name = row.path.file_name()?;
        let Some(at) = elsewhere.get(&row.path) else {
            return folder.row(name);
        };
        // A claim on the folder around another checkout isn't on it.
        if row.kind == EntryKind::Dir && at.is_checkout() {
            return claims
                .within(at)
                .and_then(|who| both(Some(who), claims.on(at)));
        }
        let named = both(folder.row(name), claims.within(at))?;
        let here = both(Some(named), claims.on(&dir.join(Path::new(name))));
        both(here, claims.on(at))
    };
    let on: Vec<Option<Who<'_>>> = rows.iter().map(&mut who).collect();
    if on.iter().any(Option::is_some) {
        on
    } else {
        Vec::new()
    }
}

/// The mark of each of `rows`, as [`who_on`] has who is on them.
#[cfg(test)]
fn marks(
    held: &[Held<'_>],
    dir: &Place,
    elsewhere: &HashMap<PathBuf, Place>,
    rows: &[RowData],
) -> Vec<Option<ClaimMark>> {
    let on = who_on(held, dir, elsewhere, rows).into_iter();
    on.map(|who| who.map(Who::mark)).collect()
}

/// The marks of a column's rows, and what they were worked out from.
#[derive(Default)]
pub(in crate::app) struct ClaimMarks {
    key: Option<Key>,
    /// One for each row, or none when no row has a mark.
    rows: Vec<Option<ClaimMark>>,
    /// By a row's place, a claim of the one agent it is marked for.
    one: HashMap<usize, usize>,
}

#[derive(PartialEq, Eq)]
pub(super) struct Key {
    pub(super) dir: PathBuf,
    /// Where the folder is, once its look has landed.
    at: Option<Place>,
    generation: u64,
    /// [`ClaimedFiles::changes`].
    changes: u64,
    /// Which claims' agents are still there: one ends without a change to the
    /// registry.
    pub(super) live: Vec<bool>,
}

impl ClaimMarks {
    pub(in crate::app) fn rows(&self) -> &[Option<ClaimMark>] {
        &self.rows
    }

    /// Whether they are of the list and the claims that `key` is of.
    pub(super) fn are_of(&self, key: &Key) -> bool {
        self.key.as_ref() == Some(key)
    }

    /// Who the row at `row` is marked for, by the claims `files` has.
    pub(super) fn who<'a>(&self, files: &'a ClaimedFiles, row: usize) -> Option<Who<'a>> {
        match self.rows.get(row).copied().flatten()? {
            ClaimMark::Several => Some(Who::Several),
            ClaimMark::One => {
                let claimed = files.claims.get(*self.one.get(&row)?)?;
                Some(Who::One(claimed.claim.owner.as_str()))
            }
        }
    }
}

impl ClaimedFiles {
    /// The claims that are `live`, each its agent and what it covers.
    pub(super) fn held<'a>(&'a self, live: &[bool]) -> Vec<Held<'a>> {
        let claims = self.claims.iter().zip(live).filter(|(_, live)| **live);
        claims
            .map(|(known, _)| (known.claim.owner.as_str(), &known.covers))
            .collect()
    }

    /// Take the look `look` at the rows of `side`. An older one is dropped.
    /// Returns whether the marks may change.
    pub(super) fn found_elsewhere(
        &mut self,
        side: Side,
        look: u64,
        places: HashMap<PathBuf, Place>,
    ) -> bool {
        let known = &mut self.elsewhere[side as usize];
        if known.look != look {
            return false;
        }
        known.landed = true;
        let changed = std::mem::take(&mut known.is_new) || known.places != places;
        known.places = places;
        changed
    }
}

impl App {
    /// Start a look at the folders and links of each open column whose list was
    /// read again, for those that lead elsewhere: a folder may be made a checkout,
    /// or a link pointed elsewhere, under the same name.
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
            let may_lead = |row: &&RowData| {
                c.view == View::Dir && matches!(row.kind, EntryKind::Dir | EntryKind::Symlink)
            };
            let paths = || c.rows.iter().filter(may_lead).map(|row| &row.path);
            let same_rows = was_here && paths().eq(known.asked.iter());
            if same_rows && !known.landed {
                // The next look at the same rows waits for this one.
                continue;
            }
            known.rows = Some((project, dir.clone(), c.list_generation));
            if !was_here {
                known.places.clear();
                known.is_new = true;
            }
            if !same_rows {
                known.asked = Arc::new(paths().cloned().collect());
            }
            known.look += 1;
            known.landed = known.asked.is_empty();
            if known.landed {
                known.places.clear();
                continue;
            }
            let (look, asked) = (known.look, Arc::clone(&known.asked));
            spawn_worker(
                self.runtime
                    .claim_looks
                    .sender(self.runtime.pane_wake_tx.clone(), Wake::ClaimLooks),
                move || Looked::Elsewhere(side, look, read_elsewhere(&asked)),
                move |_| Looked::Elsewhere(side, look, HashMap::new()),
            );
        }
    }

    /// Whether all is read that says which of `side`'s rows the live claims
    /// mark, once those are settled.
    pub(super) fn marks_are_known(&self, side: Side) -> bool {
        let marks = &self.view.project().claim_marks[side as usize];
        let Some(key) = marks.key.as_ref().filter(|key| key.live.contains(&true)) else {
            return true;
        };
        let files = &self.view.claimed_files;
        let rows = &files.elsewhere[side as usize];
        let of_folder = |(project, dir, _): &(ProjectId, PathBuf, u64)| {
            *project == self.state.active && *dir == key.dir
        };
        matches!(files.places.get(&key.dir), Some(Some(_)))
            && rows.landed
            && rows.rows.as_ref().is_some_and(of_folder)
    }

    /// What says who is on the rows `c` lists.
    pub(super) fn claims_key(&self, c: &Commander) -> Key {
        let files = &self.view.claimed_files;
        let live = files.claims.iter();
        let live = live.map(|known| self.claimers_tab(&known.claim).is_some());
        Key {
            dir: c.listing.dir.clone(),
            at: files.places.get(&c.listing.dir).cloned().flatten(),
            generation: c.list_generation,
            changes: files.changes,
            live: live.collect(),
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
        let key = self.claims_key(c);
        if self.view.project().claim_marks[side as usize].key.as_ref() == Some(&key) {
            return;
        }
        let held = files.held(&key.live);
        let who = match files.places.get(&key.dir) {
            Some(Some(dir)) if !held.is_empty() => {
                who_on(&held, dir, &files.elsewhere[side as usize].places, &c.rows)
            }
            _ => Vec::new(),
        };
        let claims = files.claims.iter().map(|known| known.claim.owner.as_str());
        let claim_of: HashMap<&str, usize> = claims.zip(0..).collect();
        let one = who.iter().enumerate().filter_map(|(row, who)| match who {
            Some(Who::One(owner)) => Some((row, *claim_of.get(owner)?)),
            _ => None,
        });
        let marks = ClaimMarks {
            one: one.collect(),
            rows: who.iter().map(|who| who.map(Who::mark)).collect(),
            key: Some(key),
        };
        self.view.project_mut().claim_marks[side as usize] = marks;
    }
}

#[cfg(test)]
mod tests {
    use super::super::Covers;
    use super::super::who::outsider_looks_in;
    use super::*;

    fn rows(dir: &Path, n: usize) -> Vec<RowData> {
        let row = |n| {
            let name = format!("file-{n:05}.rs");
            RowData {
                path: dir.join(&name),
                display: name,
                kind: EntryKind::File,
                deleted: false,
                away: false,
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
            ..Covers::default()
        };
        let wide = |cover: Cover| Covers {
            all: vec![cover],
            named: Vec::new(),
            ..Covers::default()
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

    /// A name that isn't UTF-8 has no glob on it, as [`Cover::has`] has it.
    #[test]
    fn no_glob_is_on_a_name_with_odd_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let all = Covers {
            all: vec![glob("src/*")],
            ..Covers::default()
        };
        let held = [("a", &all)];
        let mut claims = Claims::new(&held);
        assert_eq!(claims.on(&place("src/a")), Some(Who::One("a")));
        let odd = place("src").join(Path::new(OsStr::from_bytes(b"\xff")));
        assert!(!all.all[0].has(&odd));
        assert_eq!(claims.on(&odd), None);
    }

    /// `src` of a second worktree, at `/w`.
    fn src_of_another() -> Place {
        Place {
            real: "/w/src".into(),
            root: Some("/w".into()),
            repo: Some(("/r/.git".into(), "src".into())),
        }
    }

    /// The mark of the row at `path`, in `dir`, with `src` claimed by one agent
    /// in the first worktree and all in the second's by another, who works in
    /// the checkout `root`.
    fn mark_beside_a_glob(
        root: Option<&str>,
        dir: &Place,
        elsewhere: &HashMap<PathBuf, Place>,
        path: PathBuf,
    ) -> Vec<Option<ClaimMark>> {
        let src = Covers {
            all: vec![Cover::Under(place("src"))],
            named: vec![Cover::Under(place("src"))],
            ..Covers::default()
        };
        let all_in_it = Covers {
            all: vec![Cover::Glob {
                root: root.map(PathBuf::from),
                real: glob::Pattern::new("/w/src/*").unwrap(),
                repo: None,
            }],
            ..Covers::default()
        };
        let row = RowData {
            path,
            display: String::new(),
            kind: EntryKind::Symlink,
            deleted: false,
            away: false,
            entry_id: None,
        };
        marks(&[("a", &src), ("b", &all_in_it)], dir, elsewhere, &[row])
    }

    /// In a folder claimed in another worktree, a glob on what is in it doesn't
    /// count for a name that isn't UTF-8, which it isn't on.
    #[test]
    fn a_glob_in_a_folder_is_not_on_its_odd_names() {
        use std::os::unix::ffi::OsStrExt;
        let dir = src_of_another();
        let odd = dir.real.join(OsStr::from_bytes(b"\xff"));
        let got = mark_beside_a_glob(Some("/w"), &dir, &HashMap::new(), odd);
        assert_eq!(got, [Some(ClaimMark::One)]);
    }

    /// Many links to one folder of another worktree, many files claimed there
    /// and a glob from outside any repository: the claimed files are looked at
    /// for the folder once, not for each link (#2738).
    #[test]
    fn links_to_one_folder_look_at_its_claims_once() {
        let files = Covers {
            all: (0..20)
                .map(|n| Cover::Under(place(&format!("src/f{n}.rs"))))
                .collect(),
            named: (0..20)
                .map(|n| Cover::Under(place(&format!("src/f{n}.rs"))))
                .collect(),
            ..Covers::default()
        };
        let outside = Covers {
            all: vec![Cover::Glob {
                root: None,
                real: glob::Pattern::new("/x/*").unwrap(),
                repo: None,
            }],
            ..Covers::default()
        };
        let looks = |links: usize| {
            let links: Vec<RowData> = (0..links)
                .map(|n| RowData {
                    path: PathBuf::from(format!("/r/link{n}")),
                    display: String::new(),
                    kind: EntryKind::Symlink,
                    deleted: false,
                    away: false,
                    entry_id: None,
                })
                .collect();
            let led = links.iter().map(|row| (row.path.clone(), src_of_another()));
            let led: HashMap<PathBuf, Place> = led.collect();
            let held = [("a", &files), ("b", &outside)];
            let mut got = Vec::new();
            let dir = place("");
            let looks = outsider_looks_in(|| got = marks(&held, &dir, &led, &links));
            assert!(
                got.iter().all(Option::is_some),
                "premise: each link is marked"
            );
            looks
        };
        let one = looks(1);
        assert!(one > 0, "premise: the claimed files are looked at");
        assert_eq!(looks(40), one);
    }

    /// Nor is a glob claimed outside any checkout on a link to the folder.
    #[test]
    fn a_glob_in_a_folder_is_not_on_a_link_to_it() {
        let link = PathBuf::from("/r/link");
        let led = HashMap::from([(link.clone(), src_of_another())]);
        let got = mark_beside_a_glob(None, &place(""), &led, link);
        assert_eq!(got, [Some(ClaimMark::One)]);
    }
}
