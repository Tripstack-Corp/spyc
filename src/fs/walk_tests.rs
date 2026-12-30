//! The walk that `:grep` and `F` share, against the plain walk it took the place
//! of (#2837): the same files, and a count of what isn't here that is right
//! whatever leaves a file out.

use std::collections::BTreeSet;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use super::finder::find_paths;
use super::grep::{Lines, search_to_vec};
use super::not_here::{PassedBy, stand_in::NotHere};
use super::{GitFolders, Tally};

/// The walk as it was: `ignore`'s plain one.
fn plain(root: &Path) -> Vec<(PathBuf, bool)> {
    ignore::WalkBuilder::new(root)
        .standard_filters(true)
        .max_filesize(None)
        .parents(false)
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_dir() || t.is_file()))
        .map(|e| (e.path().to_path_buf(), e.file_type().unwrap().is_dir()))
        .collect()
}

fn next(seed: &mut u64, n: u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed % n
}

/// A tree of `files` files with ignore files at many levels, links, hidden names
/// and folders nobody may read. Its folders, for the test to pick from.
fn tree(root: &Path, files: usize, seed: &mut u64) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    std::fs::create_dir(root.join(".git")).unwrap();
    for n in 0..files / 12 {
        let at = &dirs[next(seed, dirs.len() as u64) as usize];
        let hidden = if next(seed, 15) == 0 { "." } else { "" };
        let dir = at.join(format!("{hidden}d{n}"));
        std::fs::create_dir(&dir).unwrap();
        dirs.push(dir);
    }
    for n in 0..files {
        let at = &dirs[next(seed, dirs.len() as u64) as usize];
        let ext = ["txt", "log", "tmp", "rs"][next(seed, 4) as usize];
        std::fs::write(at.join(format!("f{n}.{ext}")), "needle\n").unwrap();
    }
    for dir in &dirs {
        let rule = match next(seed, 12) {
            0 => "*.log\n!f1*.log\n",
            1 => "*.tmp\nd1*/\n",
            2 => "!*.tmp\n/d*\n",
            3 => "f2*\n",
            _ => continue,
        };
        let name = if next(seed, 4) == 0 {
            ".ignore"
        } else {
            ".gitignore"
        };
        std::fs::write(dir.join(name), rule).unwrap();
    }
    for n in 0..files / 40 {
        let from = &dirs[next(seed, dirs.len() as u64) as usize];
        let to = &dirs[next(seed, dirs.len() as u64) as usize];
        symlink(to, from.join(format!("link{n}"))).unwrap();
        symlink(to.join("f1.txt"), from.join(format!("lf{n}"))).unwrap();
    }
    dirs
}

fn walked(root: &Path, passed: &Tally) -> Vec<PathBuf> {
    let mut found = Vec::new();
    GitFolders::Searched.walk(root, true, passed, |entry| {
        if entry.file_type().is_some_and(|t| t.is_file()) {
            found.push(entry.path().to_path_buf());
        }
        true
    });
    found
}

fn files_of(all: &[(PathBuf, bool)]) -> BTreeSet<PathBuf> {
    let files = all.iter().filter(|(_, is_dir)| !is_dir);
    files.map(|(path, _)| path.clone()).collect()
}

#[test]
fn the_walk_finds_what_the_plain_one_did() {
    let mut found = 0;
    for mut seed in 1..=12 {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        std::fs::create_dir(&root).unwrap();
        let dirs = tree(&root, 600, &mut seed);
        let shut = &dirs[1 + next(&mut seed, dirs.len() as u64 - 1) as usize];
        std::fs::set_permissions(shut, std::fs::Permissions::from_mode(0o0)).unwrap();
        let is = walked(&root, &Tally::default());
        let was = files_of(&plain(&root));
        // A root that is a link is gone into, and one that is a file is a hit.
        let link = tmp.path().join("link");
        symlink(&root, &link).unwrap();
        let by_link = walked(&link, &Tally::default());
        std::fs::set_permissions(shut, std::fs::Permissions::from_mode(0o755)).unwrap();
        found += was.len();
        assert_eq!(is.len(), was.len(), "none twice");
        assert_eq!(is.into_iter().collect::<BTreeSet<_>>(), was);
        assert_eq!(by_link.len(), was.len());
    }
    assert!(found > 1_000, "premise: {found}");
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("a.txt");
    std::fs::write(&file, "").unwrap();
    assert_eq!(
        walked(&file, &Tally::default()),
        std::slice::from_ref(&file)
    );
    assert_eq!(walked(&tmp.path().join("none"), &Tally::default()).len(), 0);
}

/// It goes no further once told to stop.
#[test]
fn a_stopped_walk_hands_on_nothing_more() {
    let tmp = tempfile::tempdir().unwrap();
    tree(tmp.path(), 600, &mut 5);
    let mut seen = 0;
    GitFolders::Searched.walk(tmp.path(), true, &Tally::default(), |_| {
        seen += 1;
        seen < 20
    });
    assert_eq!(seen, 20);
}

/// What is counted is what the search would have read or gone into, once each:
/// nothing that is hidden, that an ignore file names or that is in a folder
/// passed by already, and in a repository inside another nothing twice.
#[test]
fn what_isnt_here_is_counted_once_and_only_where_it_was_to_be_searched() {
    for mut seed in 1..=12 {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let dirs = tree(&root, 240, &mut seed);
        let mut all = dirs[1..].to_vec();
        // Repositories inside, one of which the outer one may ignore.
        for n in 0..3 {
            let at = &dirs[next(&mut seed, dirs.len() as u64) as usize];
            let at = at.join(format!("clone{n}"));
            std::fs::create_dir_all(at.join(".git")).unwrap();
            for name in ["f1.txt", "f2.log", "d1"] {
                let path = at.join(name);
                if name == "d1" {
                    std::fs::create_dir(&path).unwrap();
                } else {
                    std::fs::write(&path, "needle\n").unwrap();
                }
                all.push(path);
            }
        }
        // What each search meets, all of it here.
        let mut met = plain(&root);
        for clone in super::finder::find_nested_git_repos(&root) {
            // An ignored one that isn't here can't be told from another folder.
            met.extend(plain(&clone).into_iter().skip(1));
        }
        let met: std::collections::BTreeMap<PathBuf, bool> = met.into_iter().collect();
        all.extend(
            met.iter()
                .filter(|(_, is_dir)| !**is_dir)
                .map(|(path, _)| path.clone()),
        );
        let away: BTreeSet<PathBuf> = (0..25)
            .map(|_| all[next(&mut seed, all.len() as u64) as usize].clone())
            .collect();
        let in_one = |path: &Path| path.ancestors().skip(1).any(|dir| away.contains(dir));
        let counts = |path: &&PathBuf| met.contains_key(*path) && !in_one(path);
        let counted: Vec<&PathBuf> = away.iter().filter(counts).collect();
        let folders = counted.iter().filter(|path| met[**path]).count();
        let files = counted.len() - folders;
        let left = |(path, is_dir): (&PathBuf, &bool)| {
            !is_dir && !in_one(path) && path.extension().is_some()
        };
        let names = met
            .iter()
            .filter(|(path, is_dir)| left((path, is_dir)))
            .count();
        let read = names - files;

        let _away: Vec<NotHere> = away.iter().map(|path| NotHere::of(path)).collect();
        let passed = Tally::default();
        let hits = search_to_vec(&root, "needle", Lines::AsFiled, 5_000, &passed).unwrap();
        assert_eq!(
            passed.so_far(),
            PassedBy { files, folders },
            "`:grep`, {away:#?}"
        );
        let hits: BTreeSet<PathBuf> = hits.into_iter().map(|hit| hit.path).collect();
        assert_eq!(hits.len(), read);

        let passed = Tally::default();
        let found: BTreeSet<PathBuf> = find_paths(&root, "", 5_000, &passed).into_iter().collect();
        assert_eq!(passed.so_far(), PassedBy { files: 0, folders }, "`F`");
        assert_eq!(found.len(), names);
    }
}
