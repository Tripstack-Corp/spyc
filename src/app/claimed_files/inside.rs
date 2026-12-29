//! Who claimed something in the row under the cursor (#2819), and what: the
//! status bar's `claims inside:` and the lines of a directory's menu.
//!
//! The row is marked by [`who_on`], which says whether that is for nobody, one
//! agent or several, and is asked again only where the marks drawn aren't of the
//! list and the claims as they are. A row without a mark names nobody here and one agent's
//! names that one; where there are several, each that has something in the row
//! is named, as the mark counts them.
//!
//! An agent whose claim is on the directory itself is on all in it, and the bar
//! says `claimed:` of it. It is named here too only for what it names inside.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::marks::{Key, who_on};
use super::who::{Covering, Held, Who};
use super::{Cover, Place};
use crate::app::{App, EntryKind, RowData, View};

/// Something an agent claimed in a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    /// Below the row, or what the row links to, or the whole path of one that is
    /// elsewhere, as another worktree's.
    pub(super) path: PathBuf,
    pub(super) is_folder: bool,
}

/// An agent with claims in a row: those claims, by their place among the
/// claims, and what they are on there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Agent {
    pub(super) claims: Vec<usize>,
    pub(super) items: Vec<Item>,
}

/// The agents with claims in the row `row`, and what they were found from.
pub(super) struct Inside {
    key: Key,
    row: PathBuf,
    kind: EntryKind,
    /// The claims on the row itself.
    on_it: Vec<usize>,
    pub(super) agents: Vec<Agent>,
}

/// Something a claim names in a row.
struct Named<'a> {
    place: Place,
    /// Each claim that names it, and where: its real path.
    by: Vec<(usize, &'a Path)>,
}

/// What `held`, each with its claim's place, names below the row that is at
/// each of `spots`, by [`super::marks`]'s rule.
fn named<'a>(held: &[(usize, Held<'a>)], spots: &[Place]) -> Vec<Named<'a>> {
    // By its path below the row.
    let mut found: BTreeMap<PathBuf, Named<'a>> = BTreeMap::new();
    for &(claim, (_, covers)) in held {
        for cover in &covers.named {
            let (real, own) = match cover {
                Cover::Checkout(root) => (root.as_path(), None),
                Cover::Under(place) => (place.real.as_path(), Some(place)),
                Cover::Glob { .. } => continue,
            };
            let below = spots.iter().find_map(|spot| {
                if let Ok(inside) = real.strip_prefix(&spot.real) {
                    let whole = || Place {
                        real: real.to_path_buf(),
                        root: Some(real.to_path_buf()),
                        repo: None,
                    };
                    return Some((inside, own.cloned().unwrap_or_else(whole)));
                }
                // The same file of another checkout.
                let own = own.filter(|own| own.root != spot.root && !spot.is_checkout())?;
                let ((shared, path), (here, start)) = own.repo.as_ref().zip(spot.repo.as_ref())?;
                let inside = path.strip_prefix(start).ok().filter(|_| shared == here)?;
                Some((inside, spot.join(inside)))
            });
            let Some((inside, place)) = below.filter(|(at, _)| !at.as_os_str().is_empty()) else {
                continue;
            };
            let known = found.entry(inside.to_path_buf());
            let known = known.or_insert_with(|| Named {
                place,
                by: Vec::new(),
            });
            known.by.push((claim, real));
        }
    }
    found.into_values().collect()
}

/// A row of a list, and the live claims.
struct Row<'a> {
    /// The folder the row is in.
    dir: &'a Place,
    data: &'a RowData,
    /// The rows that lead elsewhere.
    elsewhere: &'a HashMap<PathBuf, Place>,
    /// The live claims, each after its place among all.
    held: Vec<(usize, Held<'a>)>,
    /// The agents with a claim on the row itself.
    on_it: HashSet<&'a str>,
}

/// A path or glob that claims have, those claims, and the agents that made
/// them, each by its place among the row's.
#[derive(Default)]
struct Wide {
    claims: Vec<(usize, usize)>,
    agents: Vec<usize>,
    /// Whether it is on something named in the row.
    is_on: bool,
}

/// What of a row is found to be an agent's.
#[derive(Default)]
struct Found<'a> {
    claims: Vec<usize>,
    items: Vec<Item>,
    /// Of the path looked at now, whether a claim of the agent's is on it, and
    /// the real path one names it by.
    is_on: bool,
    by: Option<&'a Path>,
}

impl Row<'_> {
    /// The agents with claims in the row.
    fn agents(&self) -> Vec<Agent> {
        self.agents_among(&self.owners())
    }

    /// Those of `owners`, whom the row is marked for, with what they have in it.
    fn agents_among(&self, owners: &[&str]) -> Vec<Agent> {
        if owners.is_empty() {
            return Vec::new();
        }
        let spots = self.spots();
        self.all_on(owners, &named(&self.held, &spots), &spots)
    }

    /// Whom the row is marked for, as [`Self::owners_by`] has them.
    fn owners(&self) -> Vec<&str> {
        let held: Vec<Held<'_>> = self.held.iter().map(|(_, held)| *held).collect();
        let row = std::slice::from_ref(self.data);
        let on = who_on(&held, self.dir, self.elsewhere, row);
        self.owners_by(on.first().copied().flatten())
    }

    /// The agent the row is marked for, or all with a claim when it is marked
    /// for several: those of them that have something in it are found with what
    /// they have.
    fn owners_by<'s>(&'s self, mark: Option<Who<'s>>) -> Vec<&'s str> {
        match mark {
            None => Vec::new(),
            Some(Who::One(one)) => vec![one],
            Some(Who::Several) => {
                let mut seen = HashSet::new();
                let owners = self.held.iter().map(|(_, (owner, _))| *owner);
                owners.filter(|owner| seen.insert(*owner)).collect()
            }
        }
    }

    /// Where the row is: by its name and, when it leads elsewhere, there.
    fn spots(&self) -> Vec<Place> {
        let led = self.elsewhere.get(&self.data.path);
        if let Some(at) = led.filter(|at| at.is_checkout()) {
            return vec![at.clone()];
        }
        let name = self.data.path.file_name();
        let listed = name.map(|name| self.dir.join(Path::new(name)));
        listed.into_iter().chain(led.cloned()).collect()
    }

    /// What the claims of each of `agents` are on, of what is `named` in the row
    /// at each of `spots`; none for one with nothing there. One whose claim is
    /// on the row has only what it names itself; any other, also what a glob or
    /// a folder's claim of its is on.
    ///
    /// A path or glob that many claims have is matched once with it, and
    /// only where its plain text is ([`Covering`]).
    fn all_on(&self, agents: &[&str], named: &[Named<'_>], spots: &[Place]) -> Vec<Agent> {
        let number: HashMap<&str, usize> = agents.iter().copied().zip(0..).collect();
        let most = self.held.iter().map(|(n, _)| n + 1).max().unwrap_or(0);
        // By a claim's place, its agent.
        let mut whose = vec![None; most];
        let mut wide: HashMap<&Cover, Wide> = HashMap::new();
        let mut folders = HashSet::new();
        for &(n, (owner, covers)) in &self.held {
            folders.extend(covers.folders.iter().map(|folder| (n, folder.as_path())));
            whose[n] = number.get(owner).copied();
            let Some(agent) = whose[n].filter(|_| !self.on_it.contains(owner)) else {
                continue;
            };
            for cover in &covers.all {
                let known = wide.entry(cover).or_default();
                known.claims.push((n, agent));
                if !known.agents.contains(&agent) {
                    known.agents.push(agent);
                }
            }
        }
        let (covers, mut wide): (Vec<&Cover>, Vec<Wide>) = wide.into_iter().unzip();
        let mut covering = Covering::new(&covers);
        let mut found: Vec<Found<'_>> = agents.iter().map(|_| Found::default()).collect();
        for it in named {
            for &(n, real) in &it.by {
                if let Some(agent) = whose[n] {
                    let agent = &mut found[agent];
                    agent.claims.push(n);
                    agent.is_on = true;
                    agent.by.get_or_insert(real);
                }
            }
            covering.on(&it.place, |cover| {
                let known: &mut Wide = &mut wide[cover];
                known.is_on = true;
                for &agent in &known.agents {
                    found[agent].is_on = true;
                }
            });
            let is_folder = it.by.iter().any(|by| folders.contains(by));
            for agent in found.iter_mut().filter(|agent| agent.is_on) {
                agent.is_on = false;
                let real = agent.by.take().unwrap_or(&it.place.real);
                let mut below = spots
                    .iter()
                    .filter_map(|at| real.strip_prefix(&at.real).ok());
                let path = below.next().unwrap_or(real).to_path_buf();
                agent.items.push(Item { path, is_folder });
            }
        }
        for (n, agent) in wide.iter().filter(|it| it.is_on).flat_map(|it| &it.claims) {
            found[*agent].claims.push(*n);
        }
        let all = found.into_iter().filter(|agent| !agent.items.is_empty());
        let agents = all.map(
            |Found {
                 mut claims, items, ..
             }| {
                claims.sort_unstable();
                claims.dedup();
                Agent { claims, items }
            },
        );
        agents.collect()
    }
}

impl App {
    /// Find who has claims in the row under the cursor, unless `known` says it.
    /// `on_it` are the claims on the row itself.
    pub(super) fn inside(&self, on_it: &[usize], known: Option<Inside>) -> Option<Inside> {
        let c = self.state.cur();
        let row = c.rows.get(c.cursor.index)?;
        let holds = matches!(row.kind, EntryKind::Dir | EntryKind::Symlink);
        if !holds || c.view != View::Dir || self.view.claimed_files.claims.is_empty() {
            return None;
        }
        let key = self.claims_key(c);
        let same = |was: &Inside| {
            was.key == key && was.row == row.path && was.kind == row.kind && was.on_it == on_it
        };
        if let Some(known) = known.filter(same) {
            return Some(known);
        }
        let agents = self.agents_inside(row, &key, on_it);
        Some(Inside {
            row: row.path.clone(),
            kind: row.kind,
            on_it: on_it.to_vec(),
            key,
            agents,
        })
    }

    fn agents_inside(&self, row: &RowData, key: &Key, on_it: &[usize]) -> Vec<Agent> {
        let files = &self.view.claimed_files;
        let Some(Some(dir)) = files.places.get(&key.dir) else {
            return Vec::new();
        };
        let live = (0..).zip(&key.live).filter(|(_, live)| **live);
        let held = live.map(|(n, _)| n).zip(files.held(&key.live)).collect();
        let owner = |n: &usize| files.claims[*n].claim.owner.as_str();
        let row = Row {
            dir,
            data: row,
            elsewhere: &files.elsewhere[self.state.focused_side() as usize].places,
            held,
            on_it: on_it.iter().map(owner).collect(),
        };
        let marks = &self.view.project().claim_marks[self.state.focused_side() as usize];
        if marks.are_of(key) {
            let mark = marks.who(files, self.state.cur().cursor.index);
            row.agents_among(&row.owners_by(mark))
        } else {
            row.agents()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{covers, real};
    use super::*;
    use crate::git::test_support::run_git;

    /// Two repositories, one with a worktree in it and one beside it, a plain
    /// folder, and links between them.
    fn tree(at: &Path) -> Vec<PathBuf> {
        let [main, other, plain] = ["main", "other", "plain"].map(|name| at.join(name));
        for home in [&main, &other] {
            std::fs::create_dir_all(home).unwrap();
            run_git(home, &["init", "-q", "--initial-branch", "trunk"]);
            run_git(home, &["commit", "-q", "--allow-empty", "-m", "c1"]);
        }
        let (own, feat) = (main.join("trees/own"), at.join("feat"));
        for (branch, tree) in [("own", &own), ("feat", &feat)] {
            let tree = tree.to_str().unwrap();
            run_git(&main, &["worktree", "add", "-q", "-b", branch, tree]);
        }
        for home in [&main, &other, &own, &feat, &plain] {
            std::fs::create_dir_all(home.join("src/deep")).unwrap();
            for file in ["src/a.rs", "src/b.rs", "src/deep/c.rs", "top.md"] {
                std::fs::write(home.join(file), "x\n").unwrap();
            }
        }
        for (to, name) in [
            ("src", "link"),
            ("../feat/src", "theirs"),
            ("../other", "other"),
            ("../plain/src", "plain"),
            ("src/a.rs", "l.rs"),
        ] {
            std::os::unix::fs::symlink(to, main.join(name)).unwrap();
        }
        vec![main, other, plain, own, feat]
    }

    /// Of every path and glob, those said to be on a place are those that have
    /// it, whichever places were asked for before.
    #[test]
    fn what_is_on_a_place_is_what_has_it() {
        let tmp = tempfile::tempdir().unwrap();
        let at = std::fs::canonicalize(tmp.path()).unwrap();
        let homes = tree(&at);
        let paths = [
            "src",
            "src/a.rs",
            "src/b.rs",
            "src/new.rs",
            "src/deep",
            "src/deep/c.rs",
            "a.rs",
            "deep/c.rs",
            "top.md",
            "link",
            "link/a.rs",
            "l.rs",
            "theirs",
            "theirs/b.rs",
            "other/src/a.rs",
            "plain",
            "trees",
            "trees/own",
            "trees/own/src/a.rs",
            ".",
            "*",
            "**",
            "*.rs",
            "**/*.rs",
            "src/*.rs",
            "src/**",
            "src/*/c.rs",
            "src/deep/*",
            "s?c",
            "s*/deep",
            "src/[ab].rs",
            "src/[!a]*",
            "trees/*",
            "trees/own/src/*.rs",
            "l*",
        ];
        let mut all: Vec<Cover> = Vec::new();
        for home in &homes {
            for cwd in [home.clone(), home.join("src")] {
                all.extend(
                    paths
                        .map(|path| covers(&[path.to_owned()], &cwd))
                        .into_iter()
                        .flat_map(|it| it.all),
                );
            }
        }
        let every: Vec<&Cover> = all.iter().collect();
        let mut covering = Covering::new(&every);
        let mut places = vec![Place::read(at)];
        for home in &homes {
            let home = Place::read(real(home));
            let names = [
                "src",
                "src/a.rs",
                "src/new.rs",
                "src/deep",
                "src/deep/c.rs",
                "top.md",
                "link",
                "trees",
                "trees/own",
            ];
            places.extend(names.map(|name| home.join(Path::new(name))));
            places.extend(names.map(|name| Place::read(real(&home.real.join(name)))));
            places.push(home);
        }
        let mut hits = 0;
        for place in &places {
            let mut on = Vec::new();
            covering.on(place, |cover| on.push(cover));
            on.sort_unstable();
            on.dedup();
            let has: Vec<usize> = (0..all.len()).filter(|n| all[*n].has(place)).collect();
            assert_eq!(on, has, "{place:?}");
            hits += has.len();
        }
        assert!(hits > 1000, "premise: {hits}");
    }
}
