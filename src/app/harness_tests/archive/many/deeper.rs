//! An archive another open one is inside stays open, at any depth and whichever was
//! looked at last, since the inner one is read from it and written into it.

use super::super::navigation::build_nested_zip;
use super::*;

pub(super) const DEEP: [&str; 3] = ["top.zip", "middle.zip", "bundle.zip"];

/// `top.zip`, which holds `middle.zip`, which holds `bundle.zip`.
pub(super) fn build_deep(dir: &Path) {
    let middle = dir.join("middle.zip");
    build_nested_zip(&middle);
    let bytes = std::fs::read(&middle).unwrap();
    pressed::zip_of(&dir.join("top.zip"), &[("middle.zip".into(), bytes)]);
}

/// The names in the archive `inside` leads to from the one at `path`, off the disk.
fn names_on_disk(path: &Path, inside: &[&str]) -> Vec<String> {
    let mut bytes = std::fs::read(path).unwrap();
    for name in inside {
        let mut outer = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut inner = Vec::new();
        std::io::Read::read_to_end(&mut outer.by_name(name).unwrap(), &mut inner).unwrap();
        bytes = inner;
    }
    let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let names = archive.file_names();
    let mut names: Vec<String> = names.map(|name| name.unwrap().into_owned()).collect();
    names.sort();
    names
}

/// A `.tar.gz` of `in.zip` and `count` small files, each extracted as it is read.
fn build_tar_gz_around(path: &Path, zip: &[u8], count: usize) {
    let file = std::fs::File::create(path).unwrap();
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(
        file,
        flate2::Compression::default(),
    ));
    let mut add = |name: &str, body: &[u8]| {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_000_000);
        b.append_data(&mut h, name, body).unwrap();
    };
    add("in.zip", zip);
    for n in 0..count {
        add(&format!("f{n}"), b"x");
    }
    b.into_inner().unwrap().finish().unwrap();
}

impl Many {
    /// Run `effects` and land what they come to, handing back what that starts.
    pub(super) fn hop(&mut self, effects: Vec<Effect>) -> Vec<Effect> {
        for effect in effects {
            if let Some(Effect::Archive(op)) = self.app.screen_archive_effect(effect) {
                let outcome = run_archive_op(op);
                self.app.file_archive_outcome(outcome);
            }
        }
        self.app.apply_archive_outcomes().1
    }

    /// `:archive write` where the column is, and the look at each open archive that
    /// the loop's next turn has.
    pub(super) fn write_here(&mut self) {
        let here = self.app.state.cur().listing.dir.clone();
        assert!(
            self.app.mount_is_dirty(&here),
            "{}: no change",
            here.display()
        );
        let fx = self.app.cmd_archive("write");
        settle(&mut self.app, fx);
        assert!(
            !self.app.mount_is_dirty(&here),
            "{:?}",
            self.app.flash_text()
        );
        self.app.settle_archive_edits();
    }

    pub(super) fn unmount(&mut self, at: &Path) {
        self.leave();
        let fx = self.app.unmount_archive(at);
        settle(&mut self.app, fx);
        assert!(!self.mounted(at), "{:?}", self.app.flash_text());
    }

    /// Each open archive that is inside another has that one open.
    fn assert_each_has_its_outer(&self) {
        for mount in self.app.state.mounts.iter() {
            let above = mount.archive().parent().unwrap();
            assert!(
                above == self.dir || self.mounted(above),
                "{} is open and {} isn't",
                mount.archive().display(),
                above.display()
            );
        }
    }
}

/// Change the innermost of three, look again at one of them, then at more than eight
/// others, come back and write each into the one it is in, down to the disk.
#[test]
fn a_change_three_deep_reaches_the_disk_whichever_was_looked_at_last() {
    for last in 1..=DEEP.len() {
        many(|t| {
            build_deep(&t.dir);
            t.app.state.refresh_listing();
            let inner = t.walk(&DEEP);
            t.remove(&inner.join("inner.txt"));
            t.walk(&DEEP[..last]);
            for n in 0..MAX_MOUNTS + 2 {
                t.enter(n);
                t.assert_each_has_its_outer();
            }
            let top = t.dir.join("top.zip");
            assert!(names_on_disk(&top, &DEEP[1..]).contains(&"inner.txt".into()));
            for depth in (1..=DEEP.len()).rev() {
                let at = t.walk(&DEEP[..depth]);
                t.write_here();
                for n in 0..MAX_MOUNTS + 2 {
                    t.enter(n);
                    t.assert_each_has_its_outer();
                }
                if t.mounted(&at) {
                    t.unmount(&at);
                }
            }
            assert_eq!(names_on_disk(&top, &DEEP[1..]), ["deep/note.txt"]);
        });
    }
}

/// The one in the middle is changed: the innermost, with no change, goes as others
/// open, and the outermost stays.
#[test]
fn a_change_in_the_middle_keeps_the_outermost_and_not_the_innermost() {
    many(|t| {
        build_deep(&t.dir);
        t.app.state.refresh_listing();
        let inner = t.walk(&DEEP);
        let middle = t.walk(&DEEP[..2]);
        t.remove(&middle.join("README.md"));
        t.walk(&DEEP);
        for n in 0..MAX_MOUNTS {
            t.enter(n);
            t.assert_each_has_its_outer();
        }
        assert!(!t.mounted(&inner));
        assert!(t.mounted(&middle));
        assert_eq!(t.app.state.mounts.len(), MAX_MOUNTS);
    });
}

/// A column in the innermost, with no change anywhere, keeps all three.
#[test]
fn a_column_three_deep_keeps_every_archive_it_is_in() {
    many(|t| {
        build_deep(&t.dir);
        t.app.state.refresh_listing();
        let inner = t.walk(&DEEP);
        let dir = t.dir.clone();
        t.app.open_second_commander_at(&dir);
        for n in 0..MAX_MOUNTS {
            t.enter(n);
        }
        for at in inner.ancestors().take(3) {
            assert!(t.mounted(at), "{}", at.display());
        }
        assert_eq!(t.app.state.mounts.len(), MAX_MOUNTS);
    });
}

/// An inner archive is being read, and the column has left, as another opens.
#[test]
fn the_outer_one_stays_while_an_archive_in_it_is_read() {
    many(|t| {
        build_nested_zip(&t.dir.join("outer.zip"));
        t.change_all();
        t.app.state.refresh_listing();
        let outer = t.walk(&["outer.zip"]);
        let inner = outer.join("bundle.zip");
        t.app.state.focus_on_path(&inner);
        let extracting = t.app.apply(&Action::EnterOrDisplay).unwrap();
        let reading = t.hop(extracting);
        assert_eq!(
            reading.len(),
            1,
            "premise: extracted, now read: {reading:?}"
        );
        t.enter(NINTH);
        settle(&mut t.app, reading);
        assert_eq!(
            t.app.state.cur().listing.dir,
            inner,
            "{:?}",
            t.app.flash_text()
        );
        t.assert_each_has_its_outer();
        assert!(t.has_its_bytes(&inner));
    });
}

/// The same while the inner one is still being extracted: the outer one went, so
/// the inner one doesn't open without it.
#[test]
fn an_archive_whose_outer_one_went_while_it_was_extracted_says_so() {
    many(|t| {
        build_nested_zip(&t.dir.join("outer.zip"));
        t.change_all();
        t.app.state.refresh_listing();
        let outer = t.walk(&["outer.zip"]);
        let inner = outer.join("bundle.zip");
        t.app.state.focus_on_path(&inner);
        let extracting = t.app.apply(&Action::EnterOrDisplay).unwrap();
        t.enter(NINTH);
        settle(&mut t.app, extracting);
        t.assert_each_has_its_outer();
        let said = t.app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("its archive was closed"), "{said:?}");
        t.walk(&["outer.zip", "bundle.zip"]);
        assert_eq!(row_names(&t.app), ["deep/", "inner.txt"]);
        t.app.settle_archive_edits();
        assert!(!t.app.mount_is_dirty(&outer), "nothing was changed");
        t.remove(&inner.join("inner.txt"));
        t.write_here();
        t.unmount(&inner);
        t.walk(&["outer.zip"]);
        t.write_here();
        assert_eq!(names_on_disk(&outer, &["bundle.zip"]), ["deep/note.txt"]);
    });
}

/// An inner archive was written and is being read again, so no mount is of it, as
/// others open. The change is in the outer one's tree, and nowhere else.
#[test]
fn the_outer_one_stays_while_an_archive_in_it_is_read_again() {
    many(|t| {
        build_nested_zip(&t.dir.join("outer.zip"));
        t.change_all();
        t.app.state.refresh_listing();
        let inner = t.walk(&["outer.zip", "bundle.zip"]);
        t.remove(&inner.join("inner.txt"));
        let writing = t.app.cmd_archive("write");
        let reading = t.hop(writing);
        assert!(!t.mounted(&inner), "premise: it is read again");
        t.enter(NINTH);
        t.enter(NINTH + 1);
        settle(&mut t.app, reading);
        t.assert_each_has_its_outer();
        t.app.settle_archive_edits();
        t.unmount(&inner);
        t.walk(&["outer.zip"]);
        t.write_here();
        let outer = t.dir.join("outer.zip");
        assert_eq!(names_on_disk(&outer, &["bundle.zip"]), ["deep/note.txt"]);
    });
}

/// An `:archive` typed in an archive while it is read again after its write is about
/// that one: it says so and does nothing, and least of all to the one outside, which
/// holds what was just written.
#[test]
fn a_command_in_an_archive_read_again_is_not_the_outer_ones() {
    for command in ["discard", "unmount", "write", "info"] {
        many(|t| {
            let (inner, reading) = t.writes_inner();
            let did = t.app.cmd_archive(command);
            assert!(did.is_empty(), "{command}: {did:?}");
            assert!(
                matches!(t.app.state.mode, Mode::Normal),
                "{command} asks about the outer one"
            );
            let said = t.app.flash_text().unwrap_or_default();
            assert!(
                said.contains("bundle.zip is being read"),
                "{command}: {said}"
            );

            settle(&mut t.app, reading);
            assert_eq!(t.app.state.cur().listing.dir, inner, "{command}");
            let outer = t.dir.join("outer.zip");
            assert!(t.app.mount_is_dirty(&outer), "{command} dropped the write");
            t.unmount(&inner);
            t.walk(&["outer.zip"]);
            t.write_here();
            assert_eq!(names_on_disk(&outer, &["bundle.zip"]), ["deep/note.txt"]);
        });
    }
}

impl Many {
    /// Remove a member of `bundle.zip` in `outer.zip` and write it: its path, and the
    /// read of it that follows, not begun.
    fn writes_inner(&mut self) -> (PathBuf, Vec<Effect>) {
        build_nested_zip(&self.dir.join("outer.zip"));
        self.app.state.refresh_listing();
        let inner = self.walk(&["outer.zip", "bundle.zip"]);
        self.remove(&inner.join("inner.txt"));
        let writing = self.app.cmd_archive("write");
        let reading = self.hop(writing);
        assert!(!self.mounted(&inner), "premise: it is read again");
        (inner, reading)
    }

    /// What spyc says as it refuses `effect`.
    fn refusal(&mut self, effect: Effect) -> String {
        self.app.state.note_flash_drawn();
        let went = self.app.screen_archive_effect(effect);
        assert!(went.is_none(), "{went:?}");
        self.app.flash_text().unwrap_or_default().to_string()
    }
}

/// What is put in or renamed in an archive while it is read again after its write
/// goes to no other: it is refused, and done once the read is over.
#[test]
fn a_file_put_in_an_archive_read_again_is_not_put_in_the_outer_one() {
    use crate::app::file_ops::FileOp;
    use crate::app::inventory_ops::{InventoryOp, YankSource};
    many(|t| {
        let loose = t.dir.join("loose.txt");
        std::fs::write(&loose, b"loose").unwrap();
        let sources = vec![YankSource::plain(loose)];
        settle(
            &mut t.app,
            vec![Effect::Inventory(InventoryOp::Yank { sources })],
        );
        let (inner, reading) = t.writes_inner();
        let ids: Vec<String> = t
            .app
            .state
            .inventory
            .items()
            .map(|i| i.id.clone())
            .collect();
        assert_eq!(ids.len(), 1, "premise");
        let put = |ids: &[String]| Effect::Inventory(InventoryOp::put(inner.clone(), ids.to_vec()));
        let rename = || {
            Effect::FileOp(FileOp::Move {
                paths: vec![inner.join("deep")],
                dest: inner.join("deeper"),
            })
        };
        for effect in [put(&ids), rename()] {
            let said = t.refusal(effect);
            assert!(said.contains("bundle.zip is being read"), "{said}");
        }
        settle(&mut t.app, reading);
        assert_eq!(
            t.app.state.inventory.items().count(),
            1,
            "it left the inventory"
        );
        settle(&mut t.app, vec![put(&ids)]);
        t.write_here();
        t.unmount(&inner);
        t.walk(&["outer.zip"]);
        t.write_here();
        let outer = t.dir.join("outer.zip");
        assert_eq!(
            names_on_disk(&outer, &["bundle.zip"]),
            ["deep/note.txt", "loose.txt"]
        );
        assert_eq!(names_on_disk(&outer, &[]), ["README.md", "bundle.zip"]);
    });
}

/// A read after a write that fails leaves the column in an archive that isn't open.
/// What is asked for there isn't done to the outer one, which holds what was written.
#[test]
fn a_command_in_an_archive_that_could_not_be_read_again_is_not_the_outer_ones() {
    use crate::app::archive_ops::ArchiveOp;
    many(|t| {
        let (inner, reading) = t.writes_inner();
        let Some(Effect::Archive(ArchiveOp::Mount { path, .. })) = reading.first() else {
            panic!("premise: {reading:?}");
        };
        let (path, away) = (path.clone(), path.with_extension("away"));
        std::fs::rename(&path, &away).unwrap();
        let after = t.hop(reading);
        std::fs::rename(&away, &path).unwrap();
        settle(&mut t.app, after);
        assert!(!t.mounted(&inner), "premise: the read failed");
        assert_eq!(t.app.state.cur().listing.dir, inner, "premise");

        for command in ["discard", "unmount", "write"] {
            t.app.state.note_flash_drawn();
            let did = t.app.cmd_archive(command);
            assert!(did.is_empty(), "{command}: {did:?}");
            assert!(matches!(t.app.state.mode, Mode::Normal), "{command} asks");
            let said = t.app.flash_text().unwrap_or_default();
            assert!(said.contains("bundle.zip isn't open"), "{command}: {said}");
        }
        t.walk(&["outer.zip"]);
        t.write_here();
        let outer = t.dir.join("outer.zip");
        assert_eq!(names_on_disk(&outer, &["bundle.zip"]), ["deep/note.txt"]);
    });
}

/// An outer one of more members than the loop looks at each turn, with no watch on
/// its tree: the archive written into it is still a change of its own.
#[test]
fn a_write_into_an_archive_of_many_members_is_a_change_there() {
    many(|t| {
        let outer = t.dir.join("outer.tar.gz");
        build_tar_gz_around(&outer, &std::fs::read(t.at(0)).unwrap(), 300);
        t.app.state.refresh_listing();
        let inner = t.walk(&["outer.tar.gz", "in.zip"]);
        t.remove(&inner.join("README.md"));
        t.write_here();
        let mount = t.app.state.mounts.get(&outer).unwrap();
        assert!(
            mount.is_dirty(),
            "the write isn't a change of the outer one's"
        );
    });
}
