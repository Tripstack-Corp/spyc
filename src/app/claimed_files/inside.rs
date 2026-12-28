//! Who claimed something in the row under the cursor (#2819), and what: the
//! status bar's `claims inside:` and the lines of a directory's menu.
//!
//! Who is named is decided by [`who_on`], which also marks the rows, so a mark
//! never goes unexplained and a row without one names nobody here. It tells one
//! agent from several and stops there, so where there are several it is asked
//! once more for each agent, all the others taken as one.
//!
//! An agent whose claim is on the directory itself is on all in it, and the bar
//! says `claimed:` of it. It is named here too only for what it names inside.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::marks::{Key, who_on};
use super::who::{Held, Who};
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

/// Everyone `who`, which is [`who_on`] for one row, has on it.
fn everyone<'a>(held: &[Held<'a>], who: impl Fn(&[Held<'a>]) -> Option<Who<'a>>) -> Vec<&'a str> {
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
        let Some(name) = row.path.file_name() else {
            return Vec::new();
        };
        let held = files.held(&key.live);
        let side = self.state.focused_side();
        let elsewhere = &files.elsewhere[side as usize].places;
        let agents = everyone(&held, |held| {
            let on = who_on(held, dir, elsewhere, std::slice::from_ref(row));
            on.first().copied().flatten()
        });
        if agents.is_empty() {
            return Vec::new();
        }
        let listed = dir.join(Path::new(name));
        let led = elsewhere.get(&row.path);
        let spots: Vec<Place> = match led {
            Some(at) if at.is_checkout() => vec![at.clone()],
            led => std::iter::once(listed.clone())
                .chain(led.cloned())
                .collect(),
        };
        let live = (0..).zip(&key.live).filter(|(_, live)| **live);
        let held: Vec<(usize, Held<'_>)> = live.map(|(n, _)| n).zip(held).collect();
        let named = named(&held, &spots);
        let agent = |agent| self.agent_on(agent, &held, &named, &spots, on_it);
        agents.into_iter().filter_map(agent).collect()
    }

    /// What `agent`'s claims among `held` are on, of what is `named` in the row
    /// at each of `spots`. One whose claim is on the row, among `on_it`, has only
    /// what it names itself; any other, also what a glob or a folder's claim of
    /// its is on.
    fn agent_on(
        &self,
        agent: &str,
        held: &[(usize, Held<'_>)],
        named: &[Named<'_>],
        spots: &[Place],
        on_it: &[usize],
    ) -> Option<Agent> {
        let known = &self.view.claimed_files.claims;
        let is_own = |n: usize| known[n].claim.owner == agent;
        let on_all = on_it.iter().any(|&n| is_own(n));
        let mut claims = Vec::new();
        let mut items = Vec::new();
        for it in named {
            let own = held.iter().filter(|(n, _)| is_own(*n));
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
            let path = below.next().unwrap_or(real);
            items.push(Item {
                path: path.to_path_buf(),
                is_folder: it.by.iter().any(|(n, at)| {
                    let folders = &known[*n].covers.folders;
                    folders.iter().any(|folder| folder == at)
                }),
            });
        }
        claims.sort_unstable();
        claims.dedup();
        (!items.is_empty()).then_some(Agent { claims, items })
    }
}
