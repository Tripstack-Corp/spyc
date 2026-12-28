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
//! What a claim says is never shown: only its tab's label, cleaned. Which rows
//! of a list have a claim's mark is `marks`'s, by the claims that name them, and
//! whether the list has a cell for it is `cell`'s.

mod cell;
mod marks;
mod who;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::landing::spawn_worker;
use super::state::{ProjectId, Side, find_repo_root};
use super::view_state::CommandRow;
use super::{App, Effect, EntryKind, HintEntry, View, Wake};
use crate::pane::TabEntry;
use crate::state::scope_registry::ScopeClaim;
use crate::ui::status::truncate_middle;

pub(super) use cell::ClaimCell;
pub(super) use marks::ClaimMarks;

/// The columns an agent's name has on the status bar, and where the words have
/// no room.
const NAME: usize = 16;
const SHORT_NAME: usize = 8;

/// How many agents' tabs the short form lists before it counts the rest. It
/// names an agent only when it is the one.
const SHORT_TABS: usize = 2;

/// Where a file is: its real path, and in a repository the git directory its
/// worktrees share with the path inside the worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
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

impl Cover {
    fn has(&self, file: &Place) -> bool {
        let same_repo = |shared: &PathBuf| {
            let repo = file.repo.as_ref().filter(|(own, _)| own == shared);
            repo.map(|(_, at)| at.as_path())
        };
        let hit = |glob: &glob::Pattern, at: &Path| at.ancestors().any(|at| who::is_on(glob, at));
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
                reaches(root.as_ref()) && hit(real, &file.real)
                    || repo.as_ref().is_some_and(|(shared, glob)| {
                        same_repo(shared).is_some_and(|at| hit(glob, at))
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
}

/// `path` with every link followed, as far as it exists.
fn real(path: &Path) -> PathBuf {
    let whole = path.ancestors().find_map(|at| {
        let known = std::fs::canonicalize(at).ok()?;
        let rest = path.strip_prefix(at).ok()?;
        // Joining nothing would end the path in a separator.
        let nothing = rest.as_os_str().is_empty();
        Some(if nothing { known } else { known.join(rest) })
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
/// is wherever [`bases`] finds it, which may be both.
fn covers(paths: &[String], cwd: &Path) -> Covers {
    let cwd = real(cwd);
    let root = find_repo_root(&cwd).unwrap_or_else(|| cwd.clone());
    let mut out = Covers::default();
    for path in paths.iter().map(|path| path.trim()) {
        if path.is_empty() {
            continue;
        }
        let path = if path.starts_with("~/") {
            crate::paths::expand(path)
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
            if !is_glob || named.symlink_metadata().is_ok() {
                add_new(&mut out.named, own.clone());
            }
            if is_glob {
                own.extend(glob_cover(&Place::read(real(&base.join(&before))), &glob));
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
/// may start from: those it is in, else, for one still to be made, those its
/// folder is in, else those that have `before`, its part before a glob. The
/// root when neither has any.
fn bases<'a>(path: &Path, before: &Path, root: &'a Path, cwd: &'a Path) -> Vec<&'a Path> {
    if path.is_absolute() || root == cwd {
        return vec![root];
    }
    let having = |has: &dyn Fn(&Path) -> bool| -> Vec<&'a Path> {
        [root, cwd].into_iter().filter(|base| has(base)).collect()
    };
    let is_glob = |name| !before_glob(Path::new(name)).1.as_os_str().is_empty();
    let to_make = path.file_name().is_some_and(|name| !is_glob(name));
    let mut found = having(&|base| base.join(path).exists());
    if found.is_empty() && to_make {
        found = having(&|base| base.join(path).parent().is_some_and(Path::is_dir));
    }
    if found.is_empty() {
        found = having(&|base| base.join(before).exists());
    }
    if found.is_empty() { vec![root] } else { found }
}

/// What `glob` covers under `dir`. Every file of a checkout is the checkout.
fn glob_cover(dir: &Place, glob: &Path) -> Option<Cover> {
    let under = |at: &Path| {
        let at = glob::Pattern::escape(at.to_str()?);
        glob::Pattern::new(Path::new(&at).join(glob).to_str()?).ok()
    };
    let everything = ["*", "**", "**/*"].iter().any(|all| glob == Path::new(all));
    if let Some(checkout) = dir.whole_checkout().filter(|_| everything) {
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
        let named: HashSet<&String> = claim.paths.iter().collect();
        let renews = |old: &&Self| {
            old.claim.owner == claim.owner && old.claim.paths.iter().all(|p| named.contains(p))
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
    /// How often what is known here has changed.
    changes: u64,
    /// Who claimed the cursor's file, as the frame being drawn says.
    here: Vec<Claimer>,
}

/// An agent that claimed a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Claimer {
    pub(super) pane: String,
    /// Its tab's label, cleaned.
    name: String,
    /// Its tab's number, after its project's label when that isn't in view.
    tab: String,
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

/// The status bar's field for `claimers`, in words and short; `None` for none.
fn field(claimers: &[Claimer]) -> Option<(String, String)> {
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
    let words = words.collect::<Vec<_>>().join(",");
    Some((format!("claimed:{words}"), format!("c:{short}")))
}

impl App {
    /// Take what the workers read of the claims and the columns. Returns
    /// whether the frame may change.
    pub(super) fn apply_claim_looks(&mut self) -> bool {
        let landed = self.runtime.claim_looks.drain();
        let files = &mut self.view.claimed_files;
        let mut changed = false;
        for looked in landed {
            match looked {
                Looked::At(path, place) => {
                    changed = true;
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
        changed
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
            let (pid, tab_cwd) = (entry.pane.process_id(), entry.live_cwd());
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

    /// The agents that claimed the entry under the cursor, in the order they
    /// first did, each once.
    fn claimers(&self) -> Vec<Claimer> {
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
        // A folder's own look says which checkout it is in.
        let named = place(dir).filter(|_| row.kind != EntryKind::Dir);
        let named = named.and_then(|at| Some(at.join(row.path.strip_prefix(dir).ok()?)));
        let at: Vec<&Place> = named.iter().chain(place(&row.path)).collect();
        let mut out: Vec<Claimer> = Vec::new();
        for known in &files.claims {
            let mut covers = known.covers.all.iter();
            if !covers.any(|cover| at.iter().any(|file| cover.has(file))) {
                continue;
            }
            let claimer = self.claimer(&known.claim);
            out.extend(claimer.filter(|c| !out.contains(c)));
        }
        out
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
        Some(Claimer {
            pane: entry.info.id.clone(),
            name: crate::pane::tabs::strip_exit_suffix(&entry.info.shown_label()).to_owned(),
            tab: label.map_or_else(
                || number.to_string(),
                |label| {
                    let label = spyc_jar::clean::shown_name_joined(&label);
                    format!("{label}:{number}")
                },
            ),
        })
    }

    /// Settle who claimed the cursor's file, for the frame about to be drawn.
    pub(super) fn prepare_claimers(&mut self) {
        self.view.claimed_files.here = self.claimers();
    }

    /// The status bar's field for the cursor's file, in words and short.
    pub(super) fn claimed_field(&self) -> Option<(String, String)> {
        field(&self.view.claimed_files.here)
    }

    /// The menu rows of the entry under the cursor, one for each agent that
    /// claimed it. No key does the same, so they name none.
    pub(super) fn claimer_rows(&self) -> Vec<(String, String, HintEntry)> {
        let claimers = self.claimers().into_iter();
        let row = |c: Claimer| {
            let place = if c.tab.contains(':') { "" } else { "tab " };
            (
                String::new(),
                format!("claimed by {} ({place}{}): go to it", c.name, c.tab),
                HintEntry::Command(Some(CommandRow::Agent(c.pane))),
            )
        };
        claimers.map(row).collect()
    }

    /// Fire a [`Self::claimer_rows`] row: go to the tab `pane`, wherever it is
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
            for whole in [".", "**", "*", tree.to_str().unwrap()] {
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
                ("top.c", "web/top.c", false),
                ("own.c", "web/own.c", true),
                ("own.c", "own.c", false),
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
                assert_eq!(who::is_on(&glob, path), is, "{text} {path:?}");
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
        };
        let field = |c: &[Claimer]| field(c).unwrap();
        let both = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let (a, b, c) = (who("claude", "2"), who("codex", "web:1"), who("agy", "3"));
        assert_eq!(
            field(&[a.clone(), b.clone()]),
            both("claimed:claude@2,codex@web:1", "c:@2,@web:1")
        );
        assert_eq!(field(std::slice::from_ref(&a)).1, "c:claude@2");
        assert_eq!(field(&[a, b, c]).1, "c:@2,@web:1,+1", "a third is counted");
        assert_eq!(super::field(&[]), None);
    }
}
