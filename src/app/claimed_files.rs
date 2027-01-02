//! Which agent claimed the file under the cursor (#2443): the status bar's
//! `claimed:claude@2`, and the rows of the file's menu that go to its tab.
//!
//! The claims are the scope registry's (`state::scope_registry`), what each
//! agent said it is touching through `register_scope`. [`ClaimedFiles`] is a
//! copy of them kept beside what their paths cover, renewed in the loop's
//! settle once an MCP call or a closed tab has changed the registry. The draw
//! pass reads neither: [`App::prepare_claimers`] finds who claimed the cursor's
//! file just before each frame.
//!
//! A path a claim names is relative to its agent's checkout, which often isn't
//! the one the user is looking at, so both sides are compared by their place in
//! the repository its worktrees share, and outside one by their real path. That
//! takes the disk, so a worker reads it, once for each claim and, while anything
//! is claimed, for each directory a column shows and for the folder or link
//! under the cursor; the name appears when it lands ([`Wake::ClaimLooks`]). A
//! claim on a whole checkout is that checkout's alone, and one on a folder is on
//! no checkout inside it. A glob matches as the registry's own overlap rule has
//! it, `*` crossing a `/`, so what shows here is what a waiting merge waits on.
//!
//! What a claim says of itself is never shown: only its tab's label and the
//! paths it is on, cleaned. Which rows of a list have a claim's mark is
//! `marks`'s, by the claims that name them, and whether the list has a cell for
//! it is `cell`'s. Who claimed something in a directory is `inside`'s, and the
//! lines of a menu that say it all are `menu`'s.

mod cell;
mod inside;
mod marks;
mod menu;
mod who;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use self::who::is_on_or_above;
use super::landing::spawn_worker;
use super::state::{ProjectId, Side, find_repo_root};
use super::{App, Effect, EntryKind, View, Wake};
use crate::pane::TabEntry;
use crate::state::scope_registry::{ScopeClaim, ScopeIntent, alternatives, brackets_as_named};
use crate::ui::status::truncate_middle;

pub(super) use cell::ClaimCell;
pub(super) use marks::ClaimMarks;
#[cfg(test)]
pub(super) use who::matches_in;

/// The columns an agent's name has on the status bar, and where the words have
/// no room.
const NAME: usize = 16;
const SHORT_NAME: usize = 8;

/// How many agents' tabs the short form lists before it counts the rest. It
/// names an agent only when it is the one.
const SHORT_TABS: usize = 2;

/// Where a file is: its real path, and in a repository the git directory its
/// worktrees share with the path inside the worktree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Place {
    real: PathBuf,
    /// The root of the checkout it is in.
    root: Option<PathBuf>,
    repo: Option<(PathBuf, PathBuf)>,
}

impl Place {
    /// Read where `real`, a path with no link left to follow, is.
    fn read(real: PathBuf) -> Self {
        let root = find_repo_root(&real);
        let repo = root.as_ref().and_then(|root| {
            let shared = crate::git::discovery::common_dir(root)?;
            Some((shared, real.strip_prefix(root).ok()?.to_path_buf()))
        });
        Self { real, root, repo }
    }

    /// The place of `inside`, a path relative to this one.
    fn join(&self, inside: &Path) -> Self {
        // Joining nothing would end the path in a separator, which a glob on
        // what is in the folder matches.
        if inside.as_os_str().is_empty() {
            return self.clone();
        }
        let repo = self.repo.as_ref();
        Self {
            real: self.real.join(inside),
            root: self.root.clone(),
            repo: repo.map(|(shared, at)| (shared.clone(), at.join(inside))),
        }
    }

    /// Whether this is a checkout's own folder.
    fn is_checkout(&self) -> bool {
        self.root.as_ref() == Some(&self.real)
    }

    /// The checkout this is the root of.
    fn whole_checkout(&self) -> Option<Cover> {
        let root = self.root.as_ref().filter(|_| self.is_checkout());
        root.cloned().map(Cover::Checkout)
    }
}

/// What one path of a claim covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cover {
    /// The checkout with this root.
    Checkout(PathBuf),
    /// A file, or a directory and all in it.
    Under(Place),
    /// What a glob matches, and all in a directory it matches.
    Glob {
        /// The checkout it is claimed in.
        root: Option<PathBuf>,
        real: glob::Pattern,
        repo: Option<(PathBuf, glob::Pattern)>,
    },
}

/// By what tells most of them apart: a list read again hashes every one.
impl Hash for Cover {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Self::Checkout(root) => root.hash(state),
            Self::Under(place) => place.real.hash(state),
            Self::Glob { real, .. } => real.as_str().hash(state),
        }
    }
}

impl Cover {
    /// Whether all it covers is under a path `inside` says yes to. A glob's
    /// text is its folder's path, escaped, before its first glob character.
    fn is_in(&self, inside: &dyn Fn(&Path) -> bool) -> bool {
        match self {
            Self::Checkout(root)
            | Self::Glob {
                root: Some(root), ..
            } => inside(root),
            Self::Under(place) => inside(&place.real),
            Self::Glob { real, .. } => inside(Path::new(real.as_str())),
        }
    }

    fn has(&self, file: &Place) -> bool {
        let same_repo = |shared: &PathBuf| {
            let repo = file.repo.as_ref().filter(|(own, _)| own == shared);
            repo.map(|(_, at)| at.as_path())
        };
        // By real path a claim made in a checkout ends where another begins.
        let reaches = |root: Option<&PathBuf>| root.is_none() || root == file.root.as_ref();
        match self {
            Self::Checkout(root) => file.root.as_ref() == Some(root),
            Self::Under(claimed) => {
                reaches(claimed.root.as_ref()) && file.real.starts_with(&claimed.real)
                    || claimed.repo.as_ref().is_some_and(|(shared, under)| {
                        same_repo(shared).is_some_and(|at| at.starts_with(under))
                    })
            }
            Self::Glob { root, real, repo } => {
                reaches(root.as_ref()) && is_on_or_above(real, &file.real)
                    || repo.as_ref().is_some_and(|(shared, glob)| {
                        same_repo(shared).is_some_and(|at| is_on_or_above(glob, at))
                    })
            }
        }
    }
}

/// What a claim covers.
#[derive(Debug, Clone, Default)]
pub(super) struct Covers {
    all: Vec<Cover>,
    /// Those of `all` a path names itself, which mark a list's rows. A glob's
    /// are none, unless a file has the glob's own characters for a name.
    named: Vec<Cover>,
    /// The real paths a path names itself that are directories.
    folders: Vec<PathBuf>,
}

/// `path` with every link followed, as far as it exists. The rest has no `//` or
/// `/./` left: a glob is matched with the text of a path.
fn real(path: &Path) -> PathBuf {
    let whole = path.ancestors().find_map(|at| {
        let known = std::fs::canonicalize(at).ok()?;
        let rest = path.strip_prefix(at).ok()?;
        Some(known.components().chain(rest.components()).collect())
    });
    whole.unwrap_or_else(|| path.to_path_buf())
}

/// [`real`], a link `path` itself names kept.
fn real_name(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => real(dir).join(name),
        _ => real(path),
    }
}

/// `path` cut before its first component with a glob's characters.
fn before_glob(path: &Path) -> (PathBuf, PathBuf) {
    let globs = |c: &std::path::Component<'_>| {
        let text = c.as_os_str().to_string_lossy();
        text.contains(['*', '?', '['])
    };
    let before: PathBuf = path.components().take_while(|c| !globs(c)).collect();
    let known = before.components().count();
    let after = path.components().skip(known).collect();
    (before, after)
}

/// Read what a claim on `paths` covers, by an agent working in `cwd`. Nothing
/// says whether a relative path starts there or at the checkout's root, so it
/// is wherever [`bases`] finds it, which may be both. Braces stand for the
/// paths they make, as the registry reads them.
fn covers(paths: &[String], cwd: &Path) -> Covers {
    let cwd = real(cwd);
    let root = find_repo_root(&cwd).unwrap_or_else(|| cwd.clone());
    let mut out = Covers::default();
    let given = paths
        .iter()
        .map(|path| path.trim())
        .filter(|p| !p.is_empty());
    let given = given.flat_map(|path| alternatives(path).unwrap_or_else(|| vec![path.to_owned()]));
    for path in given {
        let path = if path.starts_with("~/") {
            crate::paths::expand(&path)
        } else {
            PathBuf::from(path)
        };
        let (before, glob) = before_glob(&path);
        for base in bases(&path, &before, &root, &cwd) {
            // The name as given first: a glob's characters may be a file's own,
            // as in `app/[id]/page.tsx`.
            let named = base.join(&path);
            let places = [real_name(&named), real(&named)].map(Place::read);
            let mut own: Vec<Cover> = places
                .into_iter()
                .map(|place| place.whole_checkout().unwrap_or(Cover::Under(place)))
                .collect();
            let is_glob = !glob.as_os_str().is_empty();
            if named.is_dir() {
                out.folders.extend([real_name(&named), real(&named)]);
            }
            if !is_glob || named.symlink_metadata().is_ok() {
                add_new(&mut out.named, own.clone());
            }
            if is_glob {
                let dir = Place::read(real(&base.join(&before)));
                own.extend(glob_cover(&dir, &glob));
                // A folder of a web project is named `[id]`: the glob is read
                // with its brackets as named too.
                let as_named = glob.to_str().filter(|glob| glob.contains('['));
                let as_named = as_named.map(brackets_as_named);
                own.extend(as_named.and_then(|glob| glob_cover(&dir, Path::new(&glob))));
            }
            // The whole checkout holds what `cwd` would add, and is on no other
            // worktree, as a folder of it would be.
            let whole = own.contains(&Cover::Checkout(root.clone()));
            add_new(&mut out.all, own);
            if whole {
                break;
            }
        }
    }
    out
}

/// Add those of `more` that `covers` has not.
fn add_new(covers: &mut Vec<Cover>, more: Vec<Cover>) {
    for cover in more {
        if !covers.contains(&cover) {
            covers.push(cover);
        }
    }
}

/// The directories, of a checkout's `root` and the agent's `cwd`, that `path`
/// may start from: those it is in or, as a file still to be made, its folder is
/// in, else those that have `before`, its part before a glob. The root when
/// neither has any. A name the root has is still to be made under `cwd`, so
/// both are covered (#2679).
fn bases<'a>(path: &Path, before: &Path, root: &'a Path, cwd: &'a Path) -> Vec<&'a Path> {
    if path.is_absolute() || root == cwd {
        return vec![root];
    }
    let having = |has: &dyn Fn(&Path) -> bool| -> Vec<&'a Path> {
        [root, cwd].into_iter().filter(|base| has(base)).collect()
    };
    let is_glob = |name| !before_glob(Path::new(name)).1.as_os_str().is_empty();
    let to_make = path.file_name().is_some_and(|name| !is_glob(name));
    let mut found = having(&|base| {
        let at = base.join(path);
        at.exists() || to_make && at.parent().is_some_and(Path::is_dir)
    });
    if found.is_empty() {
        found = having(&|base| base.join(before).exists());
    }
    if found.is_empty() { vec![root] } else { found }
}

/// Whether `glob` matches all there is under its folder: `*`, `**`, `**/*` or
/// more `**` before the last (#2679).
fn is_everything(glob: &Path) -> bool {
    let parts: Vec<&std::ffi::OsStr> = glob.iter().collect();
    parts.split_last().is_some_and(|(last, before)| {
        (*last == "*" || *last == "**") && before.iter().all(|part| *part == "**")
    })
}

/// What `glob` covers under `dir`. Every file of a checkout is the checkout.
fn glob_cover(dir: &Place, glob: &Path) -> Option<Cover> {
    let under = |at: &Path| {
        let at = glob::Pattern::escape(at.to_str()?);
        glob::Pattern::new(Path::new(&at).join(glob).to_str()?).ok()
    };
    if let Some(checkout) = dir.whole_checkout().filter(|_| is_everything(glob)) {
        return Some(checkout);
    }
    let repo = dir.repo.as_ref();
    Some(Cover::Glob {
        root: dir.root.clone(),
        real: under(&dir.real)?,
        repo: repo.and_then(|(shared, at)| Some((shared.clone(), under(at)?))),
    })
}

/// What a worker read.
pub(super) enum Looked {
    Claim(ScopeClaim, Covers),
    At(PathBuf, Option<Place>),
    /// Which rows of a column lead elsewhere, by the look that found it.
    Elsewhere(Side, u64, HashMap<PathBuf, Place>),
}

/// A claim of the registry's.
struct Claimed {
    claim: ScopeClaim,
    /// A worker was started for it. It waits for its tab, whose directory its
    /// paths start from: a restored session's claims come before their tabs.
    asked: bool,
    /// Its look has landed.
    read: bool,
    /// What it covers. Before its look lands, what an earlier claim did that
    /// it renews.
    covers: Covers,
}

impl Claimed {
    /// `claim`, new in the registry beside or after the claims `known`. One its
    /// agent makes for all an earlier claim named, and more, covers what that
    /// did, so the name stays as the earlier one is released.
    fn new<'a>(claim: &ScopeClaim, known: impl IntoIterator<Item = &'a Self>) -> Self {
        let named: HashSet<&str> = claim.paths.iter().map(|p| p.trim()).collect();
        let renews = |old: &&Self| {
            let mut paths = old.claim.paths.iter();
            old.claim.owner == claim.owner && paths.all(|p| named.contains(p.trim()))
        };
        // The widest alone: all of them, each with what it took in turn, would
        // double with every claim of a burst.
        let renewed = known.into_iter().filter(renews);
        let widest = renewed.max_by_key(|old| old.covers.all.len());
        Self {
            claim: claim.clone(),
            asked: false,
            read: false,
            covers: widest.map_or_default(|old| old.covers.clone()),
        }
    }
}

/// The claims as last settled, and what is known of where they and the open
/// columns are.
#[derive(Default)]
pub(super) struct ClaimedFiles {
    claims: Vec<Claimed>,
    /// Where each open column's directory and the cursor's folder or link are,
    /// each `None` until its look lands.
    places: HashMap<PathBuf, Option<Place>>,
    /// The rows of each column, by [`Side`], that aren't where their names say.
    elsewhere: [marks::Elsewhere; 2],
    /// The project whose lists were in view last.
    in_view: Option<ProjectId>,
    /// How often what is known here of the claims and the rows has changed.
    changes: u64,
    /// Who claimed something in the cursor's directory, until that changes.
    inside: Option<inside::Inside>,
    /// The status bar's field for the cursor's file, as the frame being drawn
    /// has it.
    field: Option<(String, String)>,
}

/// An agent that claimed a file, or something in a directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Claimer {
    pub(super) pane: String,
    /// Its tab's label, cleaned.
    name: String,
    /// Its tab's number, after its project's label when that isn't in view.
    tab: String,
    /// Its project's label, cleaned, when that isn't in view.
    project: Option<String>,
    /// Its tab's number.
    number: usize,
    intent: &'static str,
    /// When it claimed it, in seconds since the epoch; 0 where nothing says.
    since: u64,
    /// What it claimed in a directory.
    items: Vec<inside::Item>,
    /// The ids of its claims on the entry.
    ids: Vec<u64>,
}

/// Whether the agent in `entry`'s tab is the one that made `claim` from it, and
/// is still there. A shell runs one agent after another, and the registry
/// keeps the claims of those that ended. The agent of now made none from before
/// it started; one that started in the claim's own second, or whose start
/// doesn't read, isn't taken for the claimer.
fn holds(entry: &TabEntry, claim: &ScopeClaim) -> bool {
    let info = &entry.info;
    let made_it = |started| started != 0 && started < claim.claimed_at_secs;
    let of_now = || {
        let running = info.running.as_ref();
        super::agent_board::listed(info) && running.is_some_and(|r| made_it(r.started_epoch_secs))
    };
    !entry.pane.is_closed() && (!crate::shell::command_is_shell(&info.command) || of_now())
}

/// `claimers` as the status bar names them, in words and short; `None` for
/// none.
fn names(claimers: &[Claimer]) -> Option<(String, String)> {
    if claimers.is_empty() {
        return None;
    }
    let words = claimers.iter().map(|c| {
        let name = truncate_middle(&c.name, NAME);
        format!("{name}@{}", c.tab)
    });
    let short = match claimers {
        [one] => format!("{}@{}", truncate_middle(&one.name, SHORT_NAME), one.tab),
        several => {
            let more = several.len().saturating_sub(SHORT_TABS);
            let tabs = several.iter().take(SHORT_TABS);
            let tabs = tabs.map(|c| format!("@{}", c.tab));
            tabs.chain((more > 0).then(|| format!("+{more}")))
                .collect::<Vec<_>>()
                .join(",")
        }
    };
    Some((words.collect::<Vec<_>>().join(","), short))
}

/// The status bar's field for those who claimed the cursor's entry and those
/// who claimed something `inside` it, in words and short; `None` for none.
fn field(claimers: &[Claimer], inside: &[Claimer]) -> Option<(String, String)> {
    let on = names(claimers).map(|(w, s)| (format!("claimed:{w}"), format!("c:{s}")));
    let within = names(inside).map(|(w, s)| (format!("claims inside: {w}"), format!("ci:{s}")));
    match (on, within) {
        (Some((w, s)), Some((words, short))) => {
            Some((format!("{w} {words}"), format!("{s} {short}")))
        }
        (on, within) => on.or(within),
    }
}

impl App {
    /// Take what the workers read of the claims and the columns. Returns
    /// whether the frame may change.
    pub(super) fn apply_claim_looks(&mut self) -> bool {
        let landed = self.runtime.claim_looks.drain();
        let files = &mut self.view.claimed_files;
        let (mut changed, mut moved) = (false, false);
        for looked in landed {
            match looked {
                // Not a change to the claims or the rows: each cursor move
                // to a folder has one, and the marks are as they were.
                Looked::At(path, place) => {
                    moved = true;
                    if let Some(known) = files.places.get_mut(&path) {
                        *known = place;
                    }
                }
                Looked::Elsewhere(side, look, places) => {
                    changed |= files.found_elsewhere(side, look, places);
                }
                Looked::Claim(claim, covers) => {
                    changed = true;
                    if let Some(known) = files.claims.iter_mut().find(|c| c.claim == claim) {
                        (known.read, known.covers) = (true, covers);
                    }
                }
            }
        }
        files.changes += u64::from(changed);
        changed || moved
    }

    /// Bring the copy of the claims up to the registry, and start a look at
    /// each claim, open column and folder or link under the cursor not looked
    /// at yet. Runs after the MCP calls, which make and release claims. Returns
    /// whether a claim came or went.
    pub(super) fn settle_claimed_files(&mut self) -> bool {
        let registry = &self.state.scope_registry;
        let files = &mut self.view.claimed_files;
        let changed = !files.claims.iter().map(|c| &c.claim).eq(registry);
        if changed {
            files.changes += 1;
            let mut old = std::mem::take(&mut files.claims);
            for claim in registry {
                let claimed = match old.iter().position(|c| c.claim == *claim) {
                    Some(at) => old.swap_remove(at),
                    None => Claimed::new(claim, files.claims.iter().chain(&old)),
                };
                files.claims.push(claimed);
            }
        }
        if files.claims.is_empty() {
            files.places.clear();
            files
                .elsewhere
                .iter_mut()
                .for_each(marks::Elsewhere::forget);
            return changed;
        }
        let sides = self.state.active_sides();
        let mut open: Vec<&PathBuf> = sides
            .map(|side| &self.state.col(side).listing.dir)
            .collect();
        let c = self.state.cur();
        let row = c.rows.get(c.cursor.index).filter(|_| c.view == View::Dir);
        // Another checkout may start at a folder, and a link leads elsewhere.
        let elsewhere = |kind| matches!(kind, EntryKind::Dir | EntryKind::Symlink);
        open.extend(row.filter(|r| elsewhere(r.kind)).map(|r| &r.path));
        files.places.retain(|path, _| open.contains(&path));
        for path in open {
            if files.places.contains_key(path) {
                continue;
            }
            files.places.insert(path.clone(), None);
            let (path, failed) = (path.clone(), path.clone());
            spawn_worker(
                self.runtime
                    .claim_looks
                    .sender(self.runtime.pane_wake_tx.clone(), Wake::ClaimLooks),
                move || {
                    let place = Place::read(real(&path));
                    Looked::At(path, Some(place))
                },
                move |_| Looked::At(failed, None),
            );
        }
        for known in files.claims.iter_mut().filter(|c| !c.asked) {
            let mut tabs = self.runtime.every_tab_set().flat_map(|(_, t)| t.tabs());
            let Some(entry) = tabs.find(|t| t.info.claim_owner == known.claim.owner) else {
                continue;
            };
            known.asked = true;
            let (pid, tab_cwd) = (entry.pane.process_id(), entry.cwd_to_read());
            let (claim, failed) = (known.claim.clone(), known.claim.clone());
            spawn_worker(
                self.runtime
                    .claim_looks
                    .sender(self.runtime.pane_wake_tx.clone(), Wake::ClaimLooks),
                move || {
                    let cwd = pid.and_then(crate::proc_cwd::cwd_for_pid);
                    let covers = covers(&claim.paths, &cwd.unwrap_or(tab_cwd));
                    Looked::Claim(claim, covers)
                },
                move |_| Looked::Claim(failed, Covers::default()),
            );
        }
        self.look_elsewhere();
        changed
    }

    /// Whether every look has landed.
    #[cfg(test)]
    pub(super) fn claims_are_known(&self) -> bool {
        let files = &self.view.claimed_files;
        files.claims.iter().all(|c| !c.asked || c.read)
            && files.places.values().all(Option::is_some)
            && files.elsewhere.iter().all(marks::Elsewhere::is_known)
    }

    /// Drop each claim whose every path is in the worktree `tree`, which spyc
    /// has just removed (#2818). Its paths are known by its look; one not read
    /// yet stays. A dropped `merging` claim lets a waiting merge go on.
    pub(super) fn drop_claims_in(&mut self, tree: &Path) {
        let trees = [tree.to_path_buf(), real_name(tree)];
        let inside = |at: &Path| trees.iter().any(|tree| at.starts_with(tree));
        let claims = self.view.claimed_files.claims.iter();
        let in_tree = |known: &&Claimed| {
            let mut covers = known.covers.all.iter();
            known.read && !known.covers.all.is_empty() && covers.all(|c| c.is_in(&inside))
        };
        let gone: HashSet<u64> = claims.filter(in_tree).map(|c| c.claim.id).collect();
        if gone.is_empty() {
            return;
        }
        self.state.scope_registry.retain(|c| !gone.contains(&c.id));
        let n = gone.len();
        let s = if n == 1 { "" } else { "s" };
        let at = crate::paths::display_tilde(tree);
        self.state.note_event(&format!(
            "released {n} claim{s} in the removed worktree {at}"
        ));
    }

    /// The claims on the entry under the cursor.
    fn claims_on_it(&self) -> Vec<usize> {
        let files = &self.view.claimed_files;
        let c = self.state.cur();
        if files.claims.is_empty() || c.view != View::Dir {
            return Vec::new();
        }
        let Some(row) = c.rows.get(c.cursor.index) else {
            return Vec::new();
        };
        let place = |path: &Path| files.places.get(path)?.as_ref();
        let dir = &c.listing.dir;
        let by_name = || Some(place(dir)?.join(row.path.strip_prefix(dir).ok()?));
        // A folder's own look says which checkout it is in. Until it lands, as
        // just after a click, what its mark is drawn by does.
        let own = place(&row.path).cloned().or_else(|| {
            let side = self.state.focused_side() as usize;
            let led = files.elsewhere[side].places.get(&row.path);
            led.cloned().or_else(by_name)
        });
        let named = by_name().filter(|_| row.kind != EntryKind::Dir);
        let at: Vec<Place> = named.into_iter().chain(own).collect();
        let is_on = |known: &Claimed| {
            let mut covers = known.covers.all.iter();
            covers.any(|cover| at.iter().any(|file| cover.has(file)))
        };
        let claims = files.claims.iter().enumerate();
        let claims = claims.filter(|(_, known)| is_on(known));
        claims.map(|(n, _)| n).collect()
    }

    /// The agents of `claims` that are still there, in the order they first
    /// claimed, each once: with the claim that says most, one to merge before
    /// one to edit, then the latest.
    fn claimers_of(&self, claims: &[usize]) -> Vec<Claimer> {
        let mut out: Vec<Claimer> = Vec::new();
        for &n in claims {
            let Some(claimer) = self.claimer(&self.view.claimed_files.claims[n].claim) else {
                continue;
            };
            let says = |c: &Claimer| (c.intent == ScopeIntent::Merging.as_str(), c.since);
            match out.iter_mut().find(|c| c.pane == claimer.pane) {
                Some(known) => {
                    let mut ids = std::mem::take(&mut known.ids);
                    ids.extend(&claimer.ids);
                    if says(&claimer) > says(known) {
                        *known = claimer;
                    }
                    known.ids = ids;
                }
                None => out.push(claimer),
            }
        }
        out
    }

    /// The agents that claimed something `inside` the entry under the cursor,
    /// each with what it claimed there.
    fn claimers_inside(&self, inside: Option<&inside::Inside>) -> Vec<Claimer> {
        let agents = inside.iter().flat_map(|inside| &inside.agents);
        let claimers = agents.filter_map(|agent| {
            let claimer = self.claimers_of(&agent.claims).into_iter().next()?;
            Some(Claimer {
                items: agent.items.clone(),
                ..claimer
            })
        });
        claimers.collect()
    }

    /// The tab whose agent made `claim`, with its project and its place there;
    /// `None` once the agent has gone.
    fn claimers_tab(&self, claim: &ScopeClaim) -> Option<(ProjectId, usize, &TabEntry)> {
        self.runtime.every_tab_set().find_map(|(id, tabs)| {
            let mut tabs = tabs.tabs().iter().enumerate();
            let (tab, entry) = tabs.find(|(_, t)| t.info.claim_owner == claim.owner)?;
            holds(entry, claim).then_some((id, tab, entry))
        })
    }

    /// The agent that made `claim`; `None` once it has gone.
    fn claimer(&self, claim: &ScopeClaim) -> Option<Claimer> {
        let (id, tab, entry) = self.claimers_tab(claim)?;
        let number = tab + 1;
        let label = self.state.label_of(id).filter(|_| id != self.state.active);
        let project = label.map(|label| spyc_jar::clean::shown_name_joined(&label));
        let before = project.as_ref().map(|label| format!("{label}:"));
        Some(Claimer {
            pane: entry.info.id.clone(),
            name: entry.info.shown_label(),
            tab: format!("{}{number}", before.unwrap_or_default()),
            project,
            number,
            intent: claim.intent.as_str(),
            since: claim.claimed_at_secs,
            items: Vec::new(),
            ids: vec![claim.id],
        })
    }

    /// Settle who claimed the cursor's file, for the frame about to be drawn,
    /// and the keys an open menu names for their tabs.
    pub(super) fn prepare_claimers(&mut self) {
        let on_it = self.claims_on_it();
        let known = self.view.claimed_files.inside.take();
        let inside = self.inside(&on_it, known);
        let field = field(
            &self.claimers_of(&on_it),
            &self.claimers_inside(inside.as_ref()),
        );
        let files = &mut self.view.claimed_files;
        (files.inside, files.field) = (inside, field);
        self.refresh_claimers_keys();
    }

    /// The status bar's field for the cursor's file, in words and short.
    pub(super) fn claimed_field(&self) -> Option<(String, String)> {
        self.view.claimed_files.field.clone()
    }

    /// Fire the row of an agent in a menu: go to the tab `pane`, wherever it is
    /// by now.
    pub(super) fn go_to_claimer(&mut self, pane: &str) -> Vec<Effect> {
        match self.runtime.place_of_pane(pane) {
            Some((project, tab)) => self.go_to_agent(project, tab),
            None => self.state.flash_error(super::agent_board::CLOSED),
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::run_git;

    /// A repository at `main` with a worktree at `main/trees/feat`, and what
    /// `path`, claimed by an agent in `cwd`, covers.
    fn repo(test: impl FnOnce(&Path)) {
        let tmp = tempfile::tempdir().unwrap();
        let main = std::fs::canonicalize(tmp.path()).unwrap().join("main");
        std::fs::create_dir_all(main.join("src/app/[id]")).unwrap();
        run_git(&main, &["init", "-q", "--initial-branch", "trunk"]);
        run_git(&main, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        let tree = ["worktree", "add", "-q", "-b", "feat", "trees/feat"];
        run_git(&main, &tree);
        test(&main);
    }

    fn covered(path: &str, cwd: &Path, file: &Path) -> bool {
        let dir = Place::read(real(file.parent().unwrap()));
        let file = dir.join(Path::new(file.file_name().unwrap()));
        let covers = covers(&[path.to_owned()], cwd);
        covers.all.iter().any(|cover| cover.has(&file))
    }

    /// A file, a directory and a glob, each named as an agent may, cover the
    /// files they name and no other.
    #[test]
    fn a_claim_covers_what_it_names() {
        repo(|main| {
            let app = main.join("src/app");
            let whole = app.join("run.rs");
            for (path, file, is) in [
                ("src/app/run.rs", "src/app/run.rs", true),
                ("./src/app/run.rs", "src/app/run.rs", true),
                (" src/app/run.rs ", "src/app/run.rs", true),
                (whole.to_str().unwrap(), "src/app/run.rs", true),
                ("src/app/run.rs", "src/app/run.rs.bak", false),
                ("src/app/run.rs", "src/app", false),
                ("src/app", "src/app/run.rs", true),
                ("src/app/", "src/app/run.rs", true),
                ("src/app", "src/app", true),
                ("src/app", "src/apple.rs", false),
                ("src/*.rs", "src/app/run.rs", true),
                ("src/*.rs", "src/app/run.md", false),
                ("**/*.rs", "run.rs", true),
                ("s?c", "src/app/run.md", true),
                ("src/app/[id]/page.tsx", "src/app/[id]/page.tsx", true),
                ("src/app/[id]/page.tsx", "src/app/x/page.tsx", false),
                ("src/app/[id]/*.tsx", "src/app/[id]/page.tsx", true),
                ("src/app/[id]/*.tsx", "src/app/i/page.tsx", true),
                ("src/{app,other}/run.rs", "src/app/run.rs", true),
                ("src/{other,more}/run.rs", "src/app/run.rs", false),
                ("src/app/{run,walk}.rs", "src/app/walk.rs", true),
                ("src/{a{p,q}p,x}/run.rs", "src/app/run.rs", true),
                (".", "src/app/run.rs", true),
                ("src/[", "src/app/run.rs", false),
                ("", "src/app/run.rs", false),
            ] {
                assert_eq!(covered(path, main, &main.join(file)), is, "{path} {file}");
            }
            assert!(covered("[id]", &app, &app.join("[id]/page.tsx")), "in cwd");
        });
    }

    /// Worktrees of one repository share its claims, but a claim on a whole
    /// checkout is on that one alone.
    #[test]
    fn a_claim_in_a_worktree_is_on_the_same_file_in_every_other() {
        repo(|main| {
            let tree = main.join("trees/feat");
            let (there, here) = (tree.join("src/a.rs"), main.join("src/a.rs"));
            assert!(covered("src/a.rs", &tree, &here));
            assert!(covered("src/*.rs", &tree, &here));
            assert!(covered(there.to_str().unwrap(), main, &here));
            for whole in [".", "**", "*", "**/**", "**/**/*", tree.to_str().unwrap()] {
                assert!(covered(whole, &tree, &there), "{whole}");
                assert!(!covered(whole, &tree, &here), "{whole}");
            }
            let main_itself = main.to_str().unwrap();
            for around in [".", "**", main_itself, "trees", "trees/**", "tre*"] {
                assert!(!covered(around, main, &there), "{around}");
                assert!(covered(around, main, &main.join("trees/b")), "{around}");
            }
        });
    }

    /// The same path in another repository is another file.
    #[test]
    fn a_claim_stays_in_its_repository() {
        repo(|mine| {
            repo(|other| {
                for path in ["src/a.rs", "src", "src/*.rs"] {
                    assert!(covered(path, mine, &mine.join("src/a.rs")), "{path}");
                    assert!(!covered(path, mine, &other.join("src/a.rs")), "{path}");
                }
            });
        });
    }

    /// Outside a repository a claim goes by real path, through a link too.
    #[test]
    fn a_claim_outside_a_repository_goes_by_real_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(dir.join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.join("link")).unwrap();
        for (path, file) in [
            ("real/a", "link/a"),
            ("link/a", "real/a"),
            ("link", "real/a"),
            ("link", "link"),
            ("link/*", "real/a"),
        ] {
            assert!(covered(path, &dir, &dir.join(file)), "{path} {file}");
        }
        assert!(!covered("a", &dir.join("real"), &dir.join("a")));
    }

    /// A folder whose own name holds a glob's characters is that folder alone.
    #[test]
    fn a_glob_takes_its_folders_name_as_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        for name in ["[id]", "x*", "xy"] {
            std::fs::create_dir(dir.join(name)).unwrap();
        }
        let page = |name: &str| dir.join(name).join("page.tsx");
        assert!(covered("*.tsx", &dir.join("[id]"), &page("[id]")));
        assert!(covered("*.tsx", &dir.join("x*"), &page("x*")));
        assert!(!covered("*.tsx", &dir.join("x*"), &page("xy")));
    }

    /// A file that is still to be made is where its folder is: under the
    /// checkout's root, the agent's directory, or either.
    #[test]
    fn a_new_files_claim_is_where_its_folder_is() {
        repo(|main| {
            let app = main.join("src/app");
            for (path, file, is) in [
                ("new.rs", "src/app/new.rs", true),
                ("new.rs", "new.rs", true),
                ("new.rs", "src/new.rs", false),
                ("src/new.rs", "src/new.rs", true),
                ("[id]/new.rs", "src/app/[id]/new.rs", true),
                ("[id]/new.rs", "[id]/new.rs", false),
                ("none/new.rs", "none/new.rs", true),
                ("none/new.rs", "src/app/none/new.rs", false),
            ] {
                assert_eq!(covered(path, &app, &main.join(file)), is, "{path} {file}");
            }
        });
    }

    /// A name that is under both the checkout's root and the agent's directory
    /// may be meant from either, so both are covered. One under only one of
    /// them is there alone.
    #[test]
    fn a_name_in_two_folders_is_claimed_in_both() {
        repo(|main| {
            let web = main.join("web");
            std::fs::create_dir_all(web.join("src")).unwrap();
            let files = ["main.c", "web/main.c", "src/x.c", "web/src/x.c"];
            for file in files.iter().chain(&["top.c", "web/own.c"]) {
                std::fs::write(main.join(file), "x\n").unwrap();
            }
            for (path, file, is) in [
                ("main.c", "main.c", true),
                ("main.c", "web/main.c", true),
                ("main.c", "web/src/main.c", false),
                ("src/x.c", "src/x.c", true),
                ("src/x.c", "web/src/x.c", true),
                ("src", "src/x.c", true),
                ("src", "web/src/x.c", true),
                ("src/?.c", "src/x.c", true),
                ("src/?.c", "web/src/x.c", true),
                ("main.[ch]", "main.c", true),
                ("main.[ch]", "web/main.c", true),
                ("top.c", "top.c", true),
                ("top.c", "web/top.c", true),
                ("own.c", "web/own.c", true),
                ("own.c", "own.c", true),
                ("src/none.c", "src/none.c", true),
                ("src/none.c", "web/src/none.c", true),
                ("nowhere/none.c", "web/nowhere/none.c", false),
            ] {
                assert_eq!(covered(path, &web, &main.join(file)), is, "{path} {file}");
            }
            // The root's is the whole checkout, which holds the folder's.
            let there = main.join("trees/feat/web/main.c");
            for whole in [".", "*", "**"] {
                assert!(covered(whole, &web, &main.join("web/main.c")), "{whole}");
                assert!(!covered(whole, &web, &there), "{whole}");
            }
        });
    }

    /// A claim takes what an earlier one covers only from its own agent's, so one
    /// agent's claim never starts with what another's covers (#2679).
    #[test]
    fn a_claim_never_starts_with_another_agents_covers() {
        let claim = |owner: &str, paths: &[&str]| ScopeClaim {
            id: 1,
            owner: owner.to_owned(),
            owner_label: owner.to_owned(),
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            intent: ScopeIntent::Editing,
            pr: None,
            note: None,
            claimed_at_secs: 1,
        };
        let read = |owner: &str, covers: &str| Claimed {
            claim: claim(owner, &["x"]),
            asked: true,
            read: true,
            covers: Covers {
                all: vec![Cover::Checkout(PathBuf::from(covers))],
                ..Covers::default()
            },
        };
        let known = [read("a", "/a"), read("b", "/b")];
        for (owner, from) in [("a", Some("/a")), ("b", Some("/b")), ("c", None)] {
            let new = Claimed::new(&claim(owner, &["x", "y"]), &known);
            let want: Vec<Cover> = from
                .map(|at| Cover::Checkout(at.into()))
                .into_iter()
                .collect();
            assert_eq!(new.covers.all, want, "{owner}");
        }
    }

    /// The quick look at a glob's ends says no only where the glob does.
    #[test]
    fn a_globs_ends_are_on_all_it_matches() {
        let globs = [
            "**/a.rs",
            "**/src/*.rs",
            "src/**/a.rs",
            "src/**",
            "**",
            "*",
            "s?c",
            "src/[ab].rs",
            "src/[!b]*",
            "src/[[]id[]]/*",
            "src/a.rs",
            "[]]",
            "é*é",
        ];
        let paths = [
            "",
            "a.rs",
            "b.rs",
            "src",
            "src/",
            "src/a.rs",
            "src/b.rs",
            "src/in/a.rs",
            "in/src/a.rs",
            "src/[id]/a.rs",
            "]",
            "é",
            "éé",
            "éaé",
            "/src/a.rs",
        ];
        let mut on = 0;
        for text in globs {
            let glob = glob::Pattern::new(text).unwrap();
            for path in paths.map(Path::new) {
                let is = glob.matches_path(path);
                assert_eq!(who::Glob::new(&glob).is_on(path), is, "{text} {path:?}");
                on += usize::from(is);
            }
        }
        assert!(on > 40, "premise: {on}");
    }

    /// Each agent is named with its tab, and the short form counts those it
    /// has no room for.
    #[test]
    fn the_field_names_each_agent_and_its_tab() {
        let who = |name: &str, tab: &str| Claimer {
            pane: String::new(),
            name: name.to_owned(),
            tab: tab.to_owned(),
            ..Claimer::default()
        };
        let field = |c: &[Claimer]| field(c, &[]).unwrap();
        let both = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let (a, b, c) = (who("claude", "2"), who("codex", "web:1"), who("agy", "3"));
        assert_eq!(
            field(&[a.clone(), b.clone()]),
            both("claimed:claude@2,codex@web:1", "c:@2,@web:1")
        );
        assert_eq!(field(std::slice::from_ref(&a)).1, "c:claude@2");
        assert_eq!(
            super::field(std::slice::from_ref(&a), std::slice::from_ref(&b)).unwrap(),
            both(
                "claimed:claude@2 claims inside: codex@web:1",
                "c:claude@2 ci:codex@web:1"
            )
        );
        assert_eq!(field(&[a, b, c]).1, "c:@2,@web:1,+1", "a third is counted");
        assert_eq!(super::field(&[], &[]), None);
    }
}
