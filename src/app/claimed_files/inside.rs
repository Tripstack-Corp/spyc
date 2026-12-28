//! Who claimed something in the row under the cursor (#2819), and what: the
//! status bar's `claims inside:` and the lines of a directory's menu.
//!
//! The row is marked by [`who_on`], which says whether that is for nobody, one
//! agent or several. A row without a mark names nobody here and one agent's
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
    row: &'a RowData,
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
        let agents = self.owners();
        if agents.is_empty() {
            return Vec::new();
        }
        let spots = self.spots();
        self.all_on(&agents, &named(&self.held, &spots), &spots)
    }

    /// The agent the row is marked for, or all with a claim when it is marked
    /// for several: those of them that have something in it are found with what
    /// they have.
    fn owners(&self) -> Vec<&str> {
        let held: Vec<Held<'_>> = self.held.iter().map(|(_, held)| *held).collect();
        let row = std::slice::from_ref(self.row);
        match who_on(&held, self.dir, self.elsewhere, row).first() {
            None | Some(None) => Vec::new(),
            Some(Some(Who::One(one))) => vec![one],
            Some(Some(Who::Several)) => {
                let mut seen = HashSet::new();
                let owners = held.iter().map(|(owner, _)| *owner);
                owners.filter(|owner| seen.insert(*owner)).collect()
            }
        }
    }

    /// Where the row is: by its name and, when it leads elsewhere, there.
    fn spots(&self) -> Vec<Place> {
        let led = self.elsewhere.get(&self.row.path);
        if let Some(at) = led.filter(|at| at.is_checkout()) {
            return vec![at.clone()];
        }
        let name = self.row.path.file_name();
        let listed = name.map(|name| self.dir.join(Path::new(name)));
        listed.into_iter().chain(led.cloned()).collect()
    }

    /// What the claims of each of `agents` are on, of what is `named` in the row
    /// at each of `spots`; none for one with nothing there. One whose claim is
    /// on the row has only what it names itself; any other, also what a glob or
    /// a folder's claim of its is on.
    ///
    /// A path or glob that many claims have is matched once, and each named
    /// path only with what starts on the way up from it ([`Covering`]).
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
        let same = |was: &Inside| was.key == key && was.row == row.path && was.kind == row.kind;
        if let Some(known) = known.filter(same) {
            return Some(known);
        }
        let agents = self.agents_inside(row, &key, on_it);
        Some(Inside {
            row: row.path.clone(),
            kind: row.kind,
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
            row,
            elsewhere: &files.elsewhere[self.state.focused_side() as usize].places,
            held,
            on_it: on_it.iter().map(owner).collect(),
        };
        row.agents()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Covers, add_new, covers, real};
    use super::*;
    use crate::git::test_support::run_git;

    /// Everyone `who`, which is [`who_on`] for one row, has on it.
    fn everyone<'a>(
        held: &[Held<'a>],
        who: impl Fn(&[Held<'a>]) -> Option<Who<'a>>,
    ) -> Vec<&'a str> {
        let mut agents: Vec<&'a str> = Vec::new();
        for &(owner, _) in held {
            if !agents.contains(&owner) {
                agents.push(owner);
            }
        }
        match who(held) {
            None => return Vec::new(),
            Some(Who::One(one)) => agents.retain(|agent| *agent == one),
            Some(Who::Several) => agents.retain(|agent| {
                let others = |&(owner, covers): &Held<'a>| {
                    let owner = if owner == *agent { owner } else { "" };
                    (owner, covers)
                };
                let told: Vec<Held<'a>> = held.iter().map(others).collect();
                !matches!(who(&told), None | Some(Who::One("")))
            }),
        }
        agents
    }

    /// What [`Row::all_on`] says, asked of one agent after another, with each
    /// named path matched against each of its claims.
    fn one_by_one(row: &Row<'_>, agents: &[&str], named: &[Named<'_>]) -> Vec<Agent> {
        let spots = row.spots();
        let held = |n: usize| &row.held.iter().find(|(at, _)| *at == n).unwrap().1;
        let of = |agent: &str| {
            let is_own = |n: usize| held(n).0 == agent;
            let on_all = row.on_it.contains(agent);
            let (mut claims, mut items) = (Vec::new(), Vec::new());
            for it in named {
                let own = row.held.iter().filter(|(n, _)| is_own(*n));
                let on = own.filter(|(n, (_, covers))| {
                    let names = it.by.iter().any(|(by, _)| by == n);
                    names || !on_all && covers.all.iter().any(|cover| cover.has(&it.place))
                });
                let on: Vec<usize> = on.map(|(n, _)| *n).collect();
                if on.is_empty() {
                    continue;
                }
                claims.extend(on);
                let by = it.by.iter().find(|(n, _)| is_own(*n));
                let real = by.map_or(it.place.real.as_path(), |(_, real)| *real);
                let mut below = spots
                    .iter()
                    .filter_map(|at| real.strip_prefix(&at.real).ok());
                items.push(Item {
                    path: below.next().unwrap_or(real).to_path_buf(),
                    is_folder: it.by.iter().any(|(n, at)| {
                        let folders = &held(*n).1.folders;
                        folders.iter().any(|folder| folder == at)
                    }),
                });
            }
            claims.sort_unstable();
            claims.dedup();
            (!items.is_empty()).then_some(Agent { claims, items })
        };
        agents.iter().filter_map(|agent| of(agent)).collect()
    }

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

    fn rows(dir: &Path) -> Vec<RowData> {
        let entries = std::fs::read_dir(dir).unwrap();
        let mut paths: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
        paths.sort();
        let row = |path: PathBuf| RowData {
            display: String::new(),
            kind: if path.is_symlink() {
                EntryKind::Symlink
            } else if path.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::File
            },
            path,
            deleted: false,
            entry_id: None,
        };
        paths.into_iter().map(row).collect()
    }

    /// Seven hundred made-up sets of claims, with each row of each folder: one
    /// pass over them says what asking each agent of each path does.
    #[test]
    fn one_pass_says_what_asking_each_agent_does() {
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
        let mut pool: Vec<Covers> = Vec::new();
        for home in &homes {
            for cwd in [home.clone(), home.join("src")] {
                pool.extend(paths.map(|path| covers(&[path.to_owned()], &cwd)));
            }
            // By its whole path, from another project.
            for path in ["src/a.rs", "src", "src/*.rs", "**/c.rs"] {
                let whole = home.join(path).to_str().unwrap().to_owned();
                pool.push(covers(&[whole], &homes[2]));
            }
        }
        let place = |path: &Path| Place::read(real(path));
        let mut lists = Vec::new();
        for dir in homes
            .iter()
            .flat_map(|home| [home.clone(), home.join("src")])
        {
            lists.push(dir);
        }
        lists.extend([homes[0].join("trees"), homes[0].join("link"), at]);
        let lists: Vec<(Place, Vec<RowData>, HashMap<PathBuf, Place>)> = lists
            .iter()
            .map(|dir| {
                let rows = rows(dir);
                let leads = |row: &&RowData| {
                    row.kind == EntryKind::Symlink || row.path.join(".git").exists()
                };
                let led = rows.iter().filter(leads);
                let led = led.map(|row| (row.path.clone(), place(&row.path)));
                let led = led.collect();
                (place(dir), rows, led)
            })
            .collect();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut any = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed >> 33).unwrap() % n
        };
        let (mut several, mut wide, mut folders, mut whole) = (0, 0, 0, 0);
        for set in 0..700 {
            let agents = 1 + any(5);
            let made: Vec<(&str, Covers)> = (0..1 + any(14))
                .map(|_| {
                    let mut all = Covers::default();
                    for _ in 0..1 + any(4) {
                        let one = pool[any(pool.len())].clone();
                        add_new(&mut all.all, one.all);
                        add_new(&mut all.named, one.named);
                        all.folders.extend(one.folders);
                    }
                    (["a", "b", "c", "d", "e"][any(agents)], all)
                })
                .collect();
            // Some of them aren't live.
            let held = (0..).zip(&made).filter(|_| any(8) > 0);
            let held: Vec<(usize, Held<'_>)> = held.map(|(n, (a, c))| (n, (*a, c))).collect();
            for (dir, rows, elsewhere) in &lists {
                for row in rows.iter().filter(|row| row.kind != EntryKind::File) {
                    let at = elsewhere.get(&row.path).cloned();
                    let at =
                        at.unwrap_or_else(|| dir.join(Path::new(row.path.file_name().unwrap())));
                    let is_on = |(_, (_, covers)): &&(usize, Held<'_>)| {
                        covers.all.iter().any(|cover| cover.has(&at))
                    };
                    let row = Row {
                        dir,
                        row,
                        elsewhere,
                        on_it: held.iter().filter(is_on).map(|(_, (a, _))| *a).collect(),
                        held: held.clone(),
                    };
                    let told: Vec<Held<'_>> = held.iter().map(|(_, held)| *held).collect();
                    let owners = everyone(&told, |held| {
                        let on = who_on(held, dir, elsewhere, std::slice::from_ref(row.row));
                        on.first().copied().flatten()
                    });
                    let named = named(&row.held, &row.spots());
                    let want = one_by_one(&row, &owners, &named);
                    assert_eq!(
                        row.agents(),
                        want,
                        "set {set}, {}: {held:?}",
                        row.row.path.display()
                    );
                    several += usize::from(want.len() > 1);
                    whole += usize::from(!want.is_empty() && !row.on_it.is_empty());
                    let items = || want.iter().flat_map(|agent| &agent.items);
                    folders += usize::from(items().any(|item| item.is_folder));
                    let by: Vec<usize> =
                        named.iter().flat_map(|it| &it.by).map(|by| by.0).collect();
                    let mut claims = want.iter().flat_map(|agent| &agent.claims);
                    wide += usize::from(claims.any(|n| !by.contains(n)));
                }
            }
        }
        println!("{several} rows of several agents, {wide} with a glob's or a folder's");
        println!("{folders} with a folder, {whole} claimed themselves");
        assert!(several.min(wide).min(folders).min(whole) > 1000, "premise");
    }
}
