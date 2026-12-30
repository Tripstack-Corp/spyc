//! What an agent on another host may read of this machine's files (#2182): the
//! directories its host's path map gives, and nothing beside them.
//!
//! A path is the host's. The map gives the one here, which is then followed to
//! where it really is and refused when that is outside the mapped directory, so
//! no link in a checkout leads out of it. A git folder isn't read, whatever its
//! name, as its configuration may hold a password, and git is asked only of a
//! repository whole inside the map ([`super::git`]): one above it would tell of
//! the files beside. What a reader here says of a failure may name a path of this
//! machine's, so it isn't passed on.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::deadline::READ_TOOL_TIMEOUT;
use super::super::protocol::call_with_timeout;
use super::super::readers::{found_to_json, grep_matches_to_json, read_file_content};
use super::Reading;
use super::git::{NoPatch, Repository, Unanswered};
use crate::config::remote_map::PathMap;
use crate::fs::{GitFolders, Tally};
use crate::git::discovery::is_git_folder;

/// The longest query or pattern, in bytes.
const QUERY_MOST: usize = 1024;

/// A read a far agent asks for.
pub(super) struct Read<'a> {
    pub map: &'a PathMap,
    pub host: &'a str,
    /// The directory there its tab started in.
    pub cwd: Option<&'a str>,
    pub args: &'a Value,
}

/// A path here a far agent may read, and the mapped directory it is in, both as
/// the disk has them.
#[derive(Debug)]
struct Place {
    here: PathBuf,
    within: PathBuf,
}

impl Read<'_> {
    /// Where `there`, a path on the host, is here.
    fn place(&self, there: &str) -> Result<Place, String> {
        let Some((within, here)) = self.map.holding(there) else {
            return Err(self.unmapped(there));
        };
        let real = |path: &Path| {
            std::fs::canonicalize(path)
                .map_err(|_| format!("{there}: spyc's machine has nothing at the path it maps to"))
        };
        let (within, here) = (real(within)?, real(&here)?);
        if !here.starts_with(&within) {
            return Err(format!(
                "refused: {there} leads out of the directory the map gives"
            ));
        }
        let git = |c: Component| c.as_os_str().eq_ignore_ascii_case(".git");
        // What the mapped directory is itself in is the user's own to know.
        let mut folders = (here.ancestors()).take_while(|dir| dir.starts_with(&within));
        if here.components().any(git) || folders.any(is_git_folder) {
            return Err(format!(
                "refused: {there} is in a repository's own git folder"
            ));
        }
        Ok(Place { here, within })
    }

    /// Why `there` can't be read.
    fn unmapped(&self, there: &str) -> String {
        let host = self.host;
        if self.map.is_empty() {
            return format!(
                "refused: this reads the files of the machine spyc runs on, and its user maps no \
                 directory of {host} to one there. `map` under `[remote.hosts.{host}]` in the \
                 user's own configuration does that."
            );
        }
        let roots: Vec<&str> = self.map.roots().collect();
        format!(
            "refused: {there} is in no directory of {host} the user maps to one on spyc's machine: {}",
            roots.join(", ")
        )
    }

    /// The directory there a call is about: the one it names, else the tab's.
    fn root_there(&self) -> Result<&str, String> {
        self.args["root"].as_str().or(self.cwd).ok_or_else(|| {
            let roots: Vec<&str> = self.map.roots().collect();
            if roots.is_empty() {
                self.unmapped("")
            } else {
                format!("give `root`, a directory under: {}", roots.join(", "))
            }
        })
    }

    fn root(&self) -> Result<Place, String> {
        self.place(self.root_there()?)
    }

    /// The root's repository. Whether its parts are inside the map is seen as
    /// it is opened.
    fn repository(&self) -> Result<Repository, String> {
        let root = self.root()?;
        let top = (root.here.ancestors()).find(|dir| dir.join(".git").symlink_metadata().is_ok());
        let Some(top) = top else {
            let there = self.root_there()?;
            return Err(format!("refused: {there} is in no git repository"));
        };
        if !top.starts_with(&root.within) {
            return Err(
                "refused: the map gives a part of this repository, and git would tell of the \
                 rest. Mapping the whole repository allows it."
                    .into(),
            );
        }
        let real = |(_, here): &(String, PathBuf)| std::fs::canonicalize(here).ok();
        Ok(Repository {
            top: top.to_path_buf(),
            within: root.within.clone(),
            dirs: self.map.pairs().iter().filter_map(real).collect(),
        })
    }

    /// `get_file_content`: a file's text.
    pub(super) fn file(&self) -> Result<String, String> {
        let path = self.args["path"].as_str().unwrap_or_default();
        if path.is_empty() {
            return Err("missing required parameter: path".into());
        }
        let there = if Path::new(path).is_absolute() {
            path.to_string()
        } else {
            format!("{}/{path}", self.root_there()?.trim_end_matches('/'))
        };
        let here = self.place(&there)?.here;
        read_file_content(&here).map_err(|why| {
            let why = why.strip_prefix(&format!("{}: ", here.display()));
            format!("{there}: {}", why.unwrap_or("it can't be read"))
        })
    }

    /// `git_diff`: the patch.
    pub(super) fn diff(&self, reading: Arc<Reading>) -> Result<String, String> {
        let (repo, mut args) = (self.repository()?, self.args.clone());
        let given = super::super::arguments::paths("git_diff", &self.args["paths"])?;
        args["paths"] = self.paths_by_top(&given, &repo.top)?.into();
        timed("git_diff", reading, move || repo.diff(&args))?.map_err(|why| match why {
            NoPatch::Unread(why) => pathless("git_diff", &why),
            NoPatch::Path(index, Unanswered::Inside(inside)) => format!(
                "refused: `{}` in `paths` is in another worktree or repository inside this one, \
                 whose changes this diff leaves out. Pass that one as `root`: it is `{inside}` by \
                 this one's top",
                given[index]
            ),
            NoPatch::Path(index, Unanswered::Nothing) => format!(
                "refused: `{}` in `paths` names nothing a diff has: it isn't on disk, in the index \
                 or in HEAD, or it is behind a link or in a git folder. A pattern such as `*.rs` \
                 isn't read as one, and a diff's headers name a file by the repository's top, \
                 after `a/` or `b/`",
                given[index]
            ),
        })
    }

    /// `paths`, `git_diff`'s, each by `top`, the repository's: `.` for `top`
    /// itself. One is written by `root`, or by `top` with none given, or is a
    /// whole path there, which may reach `top` through a link in the map. One
    /// that climbs above `top` is refused by its text, so nothing is told of
    /// what is outside.
    fn paths_by_top(&self, paths: &[String], top: &Path) -> Result<Vec<String>, String> {
        let from = if self.args["root"].is_null() {
            PathBuf::new()
        } else {
            let root = self.root()?.here;
            root.strip_prefix(top).unwrap_or(&root).to_path_buf()
        };
        let by_top = |there: &str| {
            let below = if Path::new(there).is_absolute() {
                let (within, here) = self.map.holding(there)?;
                let real = std::fs::canonicalize(within).ok()?;
                let here = real.join(here.strip_prefix(within).ok()?);
                let below = here.strip_prefix(top).map(Path::to_path_buf).ok();
                below.or_else(|| self.through_a_link(there, top))?
            } else {
                let mut below = from.clone();
                for part in Path::new(there).components() {
                    match part {
                        Component::ParentDir if !below.pop() => return None,
                        Component::Normal(name) => below.push(name),
                        _ => {}
                    }
                }
                below
            };
            let below = below.to_str()?;
            Some(if below.is_empty() { "." } else { below }.to_string())
        };
        let each = paths.iter().map(|there| {
            let found = by_top(there).filter(|_| !there.is_empty());
            found.ok_or_else(|| {
                format!(
                    "refused: `{there}` in `paths` is nowhere in the repository. Write a path by \
                     `root`, by the repository's top if you give no `root`, or whole as it is on {}",
                    self.host
                )
            })
        });
        each.collect()
    }

    /// `there`, a whole path on the host, by `top` where a link in the map leads
    /// to it: through the first that does, as a link below `top` is itself.
    fn through_a_link(&self, there: &str, top: &Path) -> Option<PathBuf> {
        let there = Path::new(there);
        let mut ways: Vec<&Path> = there.ancestors().collect();
        ways.reverse();
        ways.into_iter().find_map(|way| {
            let real = self.place(way.to_str()?).ok()?.here;
            let rest = there.strip_prefix(way).ok()?;
            Some(real.strip_prefix(top).ok()?.join(rest))
        })
    }

    fn limit(&self, usual: usize, most: usize) -> usize {
        let given = self.args["limit"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok());
        given.unwrap_or(usual).min(most)
    }

    /// The query `args` gives as `key`.
    fn query(&self, key: &str) -> Result<String, String> {
        let query = self.args[key].as_str().unwrap_or_default();
        if query.len() > QUERY_MOST {
            return Err(format!("refused: `{key}` is over {QUERY_MOST} bytes"));
        }
        Ok(query.to_string())
    }
}

/// The searches, `git_status` and `git_log`, whose answers name files by their
/// paths under the root alone.
pub(super) fn look(name: &str, read: &Read<'_>, reading: Arc<Reading>) -> Result<String, String> {
    match name {
        "search_paths" => {
            let (root, query) = (read.root()?.here, read.query("query")?);
            let limit = read.limit(100, 1000);
            let passed = Tally::default();
            let passed_by = passed.clone();
            let kept_back = GitFolders::KeptBack;
            let found = timed(name, reading, move || {
                crate::fs::finder::find_paths_in(&root, &query, limit, kept_back, &passed_by)
            })?;
            let under = found.iter().filter(|p| p.is_relative());
            let paths = under.map(|p| json!(p.to_string_lossy()));
            Ok(found_to_json(paths, passed.so_far()).to_string())
        }
        "search_content" => {
            let (root, pattern) = (read.root()?.here, read.query("pattern")?);
            if pattern.is_empty() {
                return Err("missing required parameter: pattern".into());
            }
            let limit = read.limit(200, 5000);
            let lines = crate::fs::grep::Lines::AsFiled;
            let passed = Tally::default();
            let passed_by = passed.clone();
            let mut found = timed(name, reading, move || {
                crate::fs::grep::search_to_vec_in(
                    &root,
                    &pattern,
                    lines,
                    limit,
                    GitFolders::KeptBack,
                    &passed_by,
                )
            })?
            .map_err(|why| pathless(name, &why))?;
            found.retain(|hit| hit.path.is_relative());
            Ok(grep_matches_to_json(&found, passed.so_far()).to_string())
        }
        "git_status" => {
            let repo = read.repository()?;
            timed(name, reading, move || repo.status())?
        }
        "git_log" => {
            let (repo, limit) = (read.repository()?, read.limit(20, 500));
            timed(name, reading, move || repo.log(limit))?
        }
        _ => Err(format!("refused: {name} reads nothing here")),
    }
}

/// `read`'s answer, in the time a read has; `reading` lasts as long as it does.
fn timed<T: Send + 'static>(
    name: &str,
    reading: Arc<Reading>,
    read: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    call_with_timeout(READ_TOOL_TIMEOUT, move || {
        let _until_done = reading;
        read()
    })
    .map_err(|why| format!("{name} {why}"))
}

/// Why the reader `name` failed, unless what it says may hold a path.
fn pathless(name: &str, why: &str) -> String {
    if why.contains('/') {
        format!("{name}: spyc's machine couldn't read that")
    } else {
        why.to_string()
    }
}
