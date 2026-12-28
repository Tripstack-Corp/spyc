//! Copies and moves of trees made at random, links in all directions, against the plain
//! copy: none loses a source, and none the plain copy does well is refused.

use super::{Apart, Copies, copy_selection_by, copy_tree_recursive, move_selection_by};
use super::{each_to, reject_self_or_nested};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Numbers from a seed (xorshift).
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 16).unwrap() % n
    }

    fn of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

/// `from` and `to`, on one disk or two.
struct World {
    near: TempDir,
    far: Option<TempDir>,
}

const IN_FROM: [&str; 9] = ["d", "d/a", "d/b", "d/s", "d/s/c", "e", "e/a", "f", "g"];

impl World {
    fn from(&self, at: &str) -> PathBuf {
        self.near.path().join("from").join(at)
    }

    fn to(&self, at: &str) -> PathBuf {
        let on = self.far.as_ref().unwrap_or(&self.near);
        on.path().join("to").join(at)
    }

    /// The same for one seed, but for where it is.
    fn made(seed: u64, two_disks: bool) -> Self {
        let dice = &mut Dice(seed);
        let near = tempfile::tempdir().unwrap();
        let far = two_disks.then(|| tempfile::tempdir_in("/dev/shm").unwrap());
        let world = Self { near, far };
        for dir in ["d/s", "e"] {
            fs::create_dir_all(world.from(dir)).unwrap();
        }
        for file in ["d/a", "d/b", "d/s/c", "e/a", "f", "g"] {
            fs::write(world.from(file), file).unwrap();
        }
        fs::create_dir_all(world.to("")).unwrap();
        for _ in 0..dice.below(3) {
            let at = world.from(dice.of(&["d/l", "d/s/l", "e/s", "l", "e/b"]));
            let leads_to = world.from(dice.of(&IN_FROM));
            let _ = match dice.below(3) {
                0 => symlink(world.to(dice.of(&["d", "f", "new"])), at),
                1 => symlink(leads_to, at),
                _ => fs::hard_link(leads_to, at),
            };
        }
        for _ in 0..dice.below(7) {
            let at = world.to(dice.of(&[
                "d", "d/a", "d/b", "d/s", "d/s/c", "d/l", "e", "e/a", "f", "g", "x", "x/y",
            ]));
            let leads_to = world.from(dice.of(&IN_FROM));
            let _ = match dice.below(8) {
                0 | 1 => fs::create_dir(at),
                2 => fs::write(at, "there"),
                3 | 4 => symlink(leads_to, at),
                5 => symlink(world.to(dice.of(&["d", "x", "f", "nowhere"])), at),
                6 => fs::hard_link(leads_to, at),
                _ => symlink(world.from(""), at),
            };
        }
        world
    }

    /// Every path under `from`, with its number and what it holds.
    fn sources(&self) -> BTreeMap<PathBuf, (u64, String)> {
        let mut all = BTreeMap::new();
        walk(&self.from(""), Path::new(""), &mut all);
        all
    }

    fn ends(&self) -> Vec<(PathBuf, String)> {
        let mut all = BTreeMap::new();
        walk(&self.to(""), Path::new(""), &mut all);
        let here =
            [self.near.path(), self.to("").parent().unwrap()].map(|p| p.display().to_string());
        (all.into_iter())
            .map(|(at, (_, held))| (at, held.replace(&here[0], "W").replace(&here[1], "W")))
            .collect()
    }
}

fn walk(root: &Path, at: &Path, all: &mut BTreeMap<PathBuf, (u64, String)>) {
    for entry in fs::read_dir(root.join(at)).into_iter().flatten().flatten() {
        let there = entry.metadata().unwrap();
        let at = at.join(entry.file_name());
        let held = if there.is_dir() {
            walk(root, &at, all);
            "/".to_string()
        } else if there.is_symlink() {
            format!("-> {}", fs::read_link(entry.path()).unwrap().display())
        } else {
            fs::read_to_string(entry.path()).unwrap()
        };
        all.insert(at, (there.ino(), held));
    }
}

/// The copy with nothing known of what it copies.
fn plainly(sources: &[&Path], dest: &Path) -> std::io::Result<()> {
    let mut copies = Copies::of(&[], Apart::default(), "copy");
    if !dest.is_dir() && (sources.len() > 1 || dest.exists()) {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    for (n, src) in sources.iter().enumerate() {
        let one_name = |other: &&&Path| other.file_name() == src.file_name() && *other != src;
        if sources[..n].iter().any(|other| one_name(&other)) {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
    }
    for src in sources {
        let dst = if dest.is_dir() {
            dest.join(src.file_name().unwrap())
        } else {
            dest.to_path_buf()
        };
        reject_self_or_nested(src, &dst, "copy")?;
        copy_tree_recursive(src, &dst, false, &mut copies)?;
    }
    Ok(())
}

#[test]
fn no_tree_is_lost_and_no_good_copy_refused() {
    let rounds = std::env::var("ANY_TREE_ROUNDS").map_or(400, |n| n.parse().unwrap());
    let (mut wrong, mut good, mut refused) = (Vec::new(), 0, 0);
    for seed in 1..=rounds {
        let seed = seed * 0x9E37_79B9;
        for (moves, two_disks) in [(false, false), (false, true), (true, true)] {
            let dice = &mut Dice(seed ^ 0xABCD);
            let picked: Vec<&str> = (0..=dice.below(3)).map(|_| dice.of(&IN_FROM)).collect();
            let into = dice.of(&["", "", "", "d", "x", "e"]);
            let (one, two) = (World::made(seed, two_disks), World::made(seed, two_disks));
            let run = |world: &World, plain: bool| {
                let sources: Vec<PathBuf> = picked.iter().map(|at| world.from(at)).collect();
                let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
                let dest = world.to(into);
                if plain {
                    return plainly(&sources, &dest);
                }
                let verb = if moves { "move" } else { "copy" };
                let mut copies = Copies::begin(&each_to(&sources, &dest), &[], verb)?;
                if moves {
                    move_selection_by(&sources, &dest, &mut copies)
                } else {
                    copy_selection_by(&sources, &dest, &mut copies)
                }
            };
            let how =
                format!("seed {seed:#x}, moves {moves}, two {two_disks}, {picked:?} to {into:?}");
            let was = (one.sources(), two.sources(), one.ends());
            let (plain, did) = (run(&one, true), run(&two, false));
            let plain_is_good = plain.is_ok() && one.sources() == was.0;
            let now = two.sources();
            if did.is_err() {
                refused += 1;
            }
            // Picked twice, or one in another, what is moved first isn't there again.
            let apart = (picked.iter().enumerate()).all(|(n, at)| {
                (picked.iter().enumerate())
                    .all(|(m, other)| n == m || !Path::new(at).starts_with(other))
            });
            if plain_is_good && did.is_err() && (apart || !moves) {
                wrong.push(format!(
                    "REFUSED {how}: {did:?}\n  to was {:?}\n  from was {:?}",
                    was.2, was.1
                ));
            }
            if did.is_ok() {
                good += 1;
                // What isn't picked may be where a link there leads.
                let of_picked = |all: &BTreeMap<PathBuf, (u64, String)>| {
                    let mut all = all.clone();
                    all.retain(|at, _| picked.iter().any(|picked| at.starts_with(picked)));
                    all
                };
                if !moves && of_picked(&now) != of_picked(&was.1) {
                    wrong.push(format!("CHANGED {how}\n  to was {:?}", was.2));
                }
                if plain_is_good && (apart || !moves) && one.ends() != two.ends() {
                    wrong.push(format!("OTHER {how}: {:?}\n  {:?}", one.ends(), two.ends()));
                }
            }
            // Whatever it said, each file picked is where it was or where it went.
            for (at, (_, held)) in &was.1 {
                if !picked.iter().any(|picked| at.starts_with(picked)) {
                    continue;
                }
                let stays = now.get(at).is_some_and(|(_, now)| now == held);
                let went = moves
                    && picked.iter().any(|src| {
                        let Ok(rest) = at.strip_prefix(src) else {
                            return false;
                        };
                        let name = Path::new(src).file_name().unwrap();
                        // Into the folder there, or as it.
                        [two.to(into).join(name), two.to(into)].iter().any(|to| {
                            let to = if rest.as_os_str().is_empty() {
                                to.clone()
                            } else {
                                to.join(rest)
                            };
                            fs::read_to_string(&to).is_ok_and(|now| now == *held)
                                || held == "/" && to.is_dir()
                                || held.starts_with("->") && to.is_symlink()
                        })
                    });
                if !stays && !went {
                    wrong.push(format!(
                        "LOST {how}: {} {did:?}\n  to was {:?}",
                        at.display(),
                        was.2
                    ));
                }
            }
        }
    }
    // What is lost or changed before what is refused.
    wrong.sort();
    assert!(good > 50 && refused > 50, "{good} {refused}");
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(25)].join("\n")
    );
}
