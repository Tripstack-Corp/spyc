//! Trees of any shape, made from a number, each moved to the trash and then found there
//! as it was: names, bytes, modes, times and links.

use super::*;
use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, utimensat};
use std::collections::BTreeMap;

pub(super) const TREES: u64 = 300;

/// The same numbers for the same `seed`.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        (self.0 >> 33) % end
    }
}

const NAMES: [&str; 8] = [
    "a",
    "b.txt",
    "two words",
    "100%25",
    "li\nne",
    "\u{e9}\u{1f980}",
    "-r",
    ".hidden",
];

/// Make the tree `seed` stands for in `folder`, with one of a few names, so that many in
/// one trash share theirs. Its path.
pub(super) fn make(seed: u64, folder: &Path) -> PathBuf {
    let mut numbers = Numbers(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) + 1);
    let at = folder.join(NAMES[numbers.below(8) as usize]);
    make_at(&at, 0, &mut numbers);
    at
}

fn make_at(at: &Path, depth: u64, numbers: &mut Numbers) {
    match numbers.below(6) {
        0 => {
            let to = ["a", "..", "nowhere", "/"][numbers.below(4) as usize];
            symlink(to, at).unwrap();
        }
        1 | 2 if depth > 0 => write(at, numbers),
        3 if depth == 0 => write(at, numbers),
        _ if depth == 4 => write(at, numbers),
        _ => {
            fs::create_dir(at).unwrap();
            for name in NAMES {
                if numbers.below(3) == 0 {
                    make_at(&at.join(name), depth + 1, numbers);
                }
            }
            let mode = [0o755, 0o700, 0o1777, 0o711][numbers.below(4) as usize];
            close_to(at, mode);
        }
    }
    let then = Timespec {
        tv_sec: numbers.below(2_000_000_000) as i64,
        tv_nsec: 123_456_000,
    };
    let times = Timestamps {
        last_access: then,
        last_modification: then,
    };
    utimensat(CWD, at, &times, AtFlags::SYMLINK_NOFOLLOW).unwrap();
    if fs::symlink_metadata(at).unwrap().is_file() {
        let mode = [0o644, 0o600, 0o755, 0o444, 0o000][numbers.below(5) as usize];
        close_to(at, mode);
    }
}

fn write(at: &Path, numbers: &mut Numbers) {
    let bytes: Vec<u8> = (0..numbers.below(3000))
        .map(|_| numbers.below(256) as u8)
        .collect();
    fs::write(at, bytes).unwrap();
}

/// All that is at `at`, by its path from there.
pub(super) fn look(at: &Path) -> BTreeMap<PathBuf, String> {
    let mut seen = BTreeMap::new();
    look_in(at, Path::new(""), &mut seen);
    seen
}

fn look_in(at: &Path, name: &Path, seen: &mut BTreeMap<PathBuf, String>) {
    let there = fs::symlink_metadata(at).unwrap();
    let what = if there.is_symlink() {
        format!("link to {:?}", fs::read_link(at).unwrap())
    } else if there.is_dir() {
        for one in fs::read_dir(at).unwrap().map(Result::unwrap) {
            look_in(&one.path(), &name.join(one.file_name()), seen);
        }
        "folder".into()
    } else {
        let mode = there.mode() & 0o7777;
        close_to(at, 0o600);
        let held = fs::read(at).unwrap();
        close_to(at, mode);
        format!("file of {held:?}")
    };
    let (mode, time) = (there.mode(), (there.mtime(), there.mtime_nsec()));
    seen.insert(name.into(), format!("{mode:o} {time:?} {what}"));
}

#[test]
fn a_tree_of_any_shape_arrives_as_it_was() {
    let place = Place::new();
    let mut arrived: BTreeMap<OsString, usize> = BTreeMap::new();
    fs::create_dir(place.at("work")).unwrap();
    for seed in 0..TREES {
        let at = make(seed, &place.at("work"));
        let was = look(&at);
        place.trash(&at).unwrap();
        let gone = fs::symlink_metadata(&at).is_err();
        assert!(gone, "{seed}: it is still there");
        let name = at.file_name().unwrap().to_owned();
        let nth = arrived.entry(name.clone()).or_default();
        *nth += 1;
        let named = rules::name_in_trash(&name, *nth);
        assert_eq!(look(&place.at("Trash/files").join(named)), was, "{seed}");
    }
    assert!(arrived.values().all(|times| *times > 1), "{arrived:?}");
    let infos = place.names_in("Trash/info").len();
    assert_eq!(infos as u64, TREES);
}
