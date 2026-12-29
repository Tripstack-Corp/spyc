//! A repository, opened to go as far as its reader may (#2182).
//!
//! spyc reads the user's own as git does ([`Opened::own`]). For an agent on
//! another host ([`Opened::within`]) a repository's own files are only words:
//! its configuration can put its working folder or its objects anywhere on
//! this machine and name programs to run. So that one is refused unless all it
//! is made of is inside the directories the reader may see, the files its
//! configuration includes aren't read, and no filter's program is run.
//!
//! Why one is refused is said without a path.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Deref;
use std::path::{Path, PathBuf};

use gix::bstr::ByteSlice;

/// What of a git folder may lead anywhere, as no read here looks at it.
const NOT_READ: [&str; 2] = ["hooks", "lfs"];

/// An open repository, and what its reader is kept to.
pub struct Opened {
    repo: gix::Repository,
    bounds: Option<Bounds>,
}

struct Bounds {
    /// The directory the working folder is in, as the disk has it.
    within: PathBuf,
    /// The directories its other parts may be in, as the disk has them.
    dirs: Vec<PathBuf>,
    /// The filters that would run a program.
    filters: BTreeSet<String>,
    /// Whether each directory of the working folder looked at is a git folder.
    git_folders: RefCell<HashMap<PathBuf, bool>>,
}

impl Deref for Opened {
    type Target = gix::Repository;
    fn deref(&self) -> &gix::Repository {
        &self.repo
    }
}

impl Opened {
    /// The repository at `root`, as git reads it.
    pub fn own(root: &Path) -> anyhow::Result<Self> {
        let repo = super::discovery::open(root)?;
        Ok(Self { repo, bounds: None })
    }

    /// The repository at `top` for a reader that may see `dirs` alone, its
    /// working folder inside `within`, one of them. Each is as the disk has it.
    pub fn within(top: &Path, within: &Path, dirs: &[PathBuf]) -> Result<Self, String> {
        let mut repo = open_without_includes(top)?;
        parts_inside(&repo, within, dirs)?;
        let filters = drop_filters(&mut repo)?;
        let bounds = Some(Bounds {
            within: within.to_path_buf(),
            dirs: dirs.to_vec(),
            filters,
            git_folders: RefCell::default(),
        });
        Ok(Self { repo, bounds })
    }

    /// Keep decoded objects in `bytes` of memory, unless configured.
    pub fn cache_objects(&mut self, bytes: usize) {
        self.repo.object_cache_size_if_unset(bytes);
    }

    /// The commit the submodule checked out at `dir` is at; `None` when none
    /// is, or its reader may not see its repository.
    pub fn head_of(&self, dir: &Path) -> Option<gix::ObjectId> {
        let sub = match &self.bounds {
            None => Self::own(dir).ok()?,
            Some(to) => Self::within(dir, &to.within, &to.dirs).ok()?,
        };
        sub.head_id().ok().map(gix::Id::detach)
    }

    /// Whether gix may look into submodules by itself. It opens each as its own
    /// configuration says, so not for a reader kept to some directories, for
    /// whom [`Self::moved_submodules`] stands in.
    pub const fn looks_into_submodules(&self) -> bool {
        self.bounds.is_none()
    }

    /// The submodules at another commit than the index has, where gix doesn't
    /// look into them.
    pub fn moved_submodules(&self) -> Vec<String> {
        use gix::index::entry::{Mode, Stage};
        if self.looks_into_submodules() {
            return Vec::new();
        }
        let (Some(workdir), Ok(index)) = (self.workdir(), self.index_or_load_from_head_or_empty())
        else {
            return Vec::new();
        };
        (index.entries().iter())
            .filter(|e| e.mode == Mode::COMMIT && e.stage() == Stage::Unconflicted)
            .filter_map(|e| {
                let path = e.path(&index).to_str_lossy().into_owned();
                let dir = workdir.join(&path);
                let own = std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir());
                let at = own.then(|| self.head_of(&dir)).flatten()?;
                (at != e.id).then_some(path)
            })
            .collect()
    }

    /// Whether `path`, under the working folder, is a git folder or in one, for
    /// a reader that sees none: its configuration may hold a password.
    pub fn keeps_back(&self, path: &str) -> bool {
        let (Some(bounds), Some(workdir)) = (&self.bounds, self.workdir()) else {
            return false;
        };
        let mut known = bounds.git_folders.borrow_mut();
        (Path::new(path).ancestors())
            .filter(|dir| !dir.as_os_str().is_empty())
            .any(|dir| {
                let look = || super::discovery::is_git_folder(&workdir.join(dir));
                *known.entry(dir.to_path_buf()).or_insert_with(look)
            })
    }

    /// Each of `paths` in the working folder that git would have put through a
    /// filter's program, with the filter's name.
    pub fn filters_left_out<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(String, String)> {
        use gix::attrs::StateRef;
        use gix::worktree::stack::state::attributes::Source;
        let Some(bounds) = self.bounds.as_ref().filter(|to| !to.filters.is_empty()) else {
            return Vec::new();
        };
        let Ok(index) = self.index_or_load_from_head_or_empty() else {
            return Vec::new();
        };
        let Ok(mut stack) = self.attributes_only(&index, Source::WorktreeThenIdMapping) else {
            return Vec::new();
        };
        let mut matches = stack.selected_attribute_matches(["filter"]);
        let mut left_out = Vec::new();
        for path in paths {
            let Ok(at) = stack.at_entry(path.as_bytes().as_bstr(), None) else {
                continue;
            };
            at.matching_attributes(&mut matches);
            let named = matches
                .iter_selected()
                .find_map(|m| match m.assignment.state {
                    StateRef::Value(name) => Some(name.as_bstr().to_str_lossy().into_owned()),
                    _ => None,
                });
            if let Some(name) = named.filter(|name| bounds.filters.contains(name)) {
                left_out.push((path.to_string(), name));
            }
        }
        left_out
    }
}

/// The repository at `top`, no file its configuration includes read.
fn open_without_includes(top: &Path) -> Result<gix::Repository, String> {
    use gix::open::{Options, Permissions, permissions::Config};
    let permissions = Permissions {
        config: Config {
            includes: false,
            ..Config::all()
        },
        ..Permissions::all()
    };
    gix::open_opts(top, Options::default().permissions(permissions))
        .map_err(|_| "spyc's machine can't open a repository there".into())
}

/// Refuse `repo` unless its working folder is inside `within` and every other
/// part of it that is read inside one of `dirs`.
fn parts_inside(repo: &gix::Repository, within: &Path, dirs: &[PathBuf]) -> Result<(), String> {
    let outside = |part: &str| {
        Err(format!(
            "refused: {part} isn't in a directory the user maps"
        ))
    };
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let inside = |path: &Path| real(path).is_some_and(|p| dirs.iter().any(|d| p.starts_with(d)));

    let workdir = repo.workdir().and_then(real);
    if !workdir.is_some_and(|dir| dir.starts_with(within)) {
        return outside("this repository's working folder");
    }
    if ![repo.git_dir(), repo.common_dir()].into_iter().all(inside) {
        return outside("this repository's git folder");
    }
    let index = repo.index_path();
    if index.symlink_metadata().is_ok() && !inside(&index) {
        return outside("this repository's index");
    }
    // Every store it borrows from, theirs too; a circle of them is an error.
    let objects = repo.objects.store_ref().path().to_path_buf();
    let Ok(mut stores) = gix::odb::alternate::resolve(objects.clone(), repo.git_dir()) else {
        return outside("an object store this repository borrows from");
    };
    stores.push(objects);
    if !stores.iter().all(|store| inside(store)) {
        return outside("an object store of this repository");
    }
    let mut folders = vec![repo.git_dir().to_path_buf(), repo.common_dir().into()];
    folders.push(repo.common_dir().join("info"));
    for store in stores {
        folders.extend([store.join("info"), store.join("pack"), store]);
    }
    for folder in folders {
        if !links_inside(&folder, &inside) {
            return outside("what a link in this repository's git folder leads to");
        }
    }
    own_settings_inside(repo, &inside)
}

/// Whether each link in `folder` that a read may follow leads `inside`. A
/// folder that isn't there has none; one that can't be listed may have any.
fn links_inside(folder: &Path, inside: &impl Fn(&Path) -> bool) -> bool {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(why) => return why.kind() == std::io::ErrorKind::NotFound,
    };
    entries.into_iter().all(|entry| {
        entry.is_ok_and(|entry| {
            let plain = entry.file_type().is_ok_and(|kind| !kind.is_symlink());
            let unread = NOT_READ.iter().any(|name| entry.file_name() == *name);
            plain || unread || inside(&entry.path())
        })
    })
}

/// Refuse the files `repo`'s own configuration names for git to read, unless
/// each is `inside`. The user's own configuration may name any.
fn own_settings_inside(
    repo: &gix::Repository,
    inside: &impl Fn(&Path) -> bool,
) -> Result<(), String> {
    use gix::config::Source;
    let config = repo.config_snapshot();
    for section in config
        .plumbing()
        .sections_by_name("core")
        .into_iter()
        .flatten()
    {
        if !matches!(section.meta().source, Source::Local | Source::Worktree) {
            continue;
        }
        for key in ["excludesFile", "attributesFile"] {
            let Some(file) = section.value(key).filter(|file| !file.is_empty()) else {
                continue;
            };
            // One that isn't whole is found from wherever spyc stands.
            let file = PathBuf::from(file.to_str_lossy().into_owned());
            if !file.is_absolute() || !inside(&file) {
                return Err(format!(
                    "refused: this repository's own `core.{key}` isn't in a directory the user maps"
                ));
            }
        }
    }
    Ok(())
}

/// Take every filter out of what `repo` was configured with, and give the
/// names of those with a program to run on the way in.
// SPYC-TRAP(far-read-runs-nothing): gix runs a filter's program for a status or
// a diff, and a repository's own configuration names it.
fn drop_filters(repo: &mut gix::Repository) -> Result<BTreeSet<String>, String> {
    let failed = || String::from("spyc's machine can't read this repository without its filters");
    let mut names = BTreeSet::new();
    let mut config = repo.config_snapshot_mut();
    loop {
        let next = (config.sections_by_name("filter").into_iter().flatten())
            .map(|section| {
                let runs = ["clean", "process"]
                    .iter()
                    .any(|k| section.contains_value_name(k));
                (
                    section.header().subsection_name().map(ToOwned::to_owned),
                    runs,
                )
            })
            .next();
        let Some((name, runs)) = next else { break };
        let named = name.as_ref().map(|name| name.as_bstr());
        if config.remove_section("filter", named).is_none() {
            return Err(failed());
        }
        if let Some(name) = name.filter(|_| runs) {
            names.insert(name.to_str_lossy().into_owned());
        }
    }
    config.commit().map_err(|_| failed())?;
    Ok(names)
}
