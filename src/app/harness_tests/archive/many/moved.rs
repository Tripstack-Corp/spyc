//! An archive, or one it is inside, stops being where it was while a change waits: spyc
//! says "wrote" only once the change is in the file the user has then, and the change
//! is pending until that.

use super::super::navigation::build_nested_zip;
use super::super::replaced::opened;
use super::deeper::{DEEP, build_deep};
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::graveyard_ops::GraveyardOp;

const EDIT: &str = "an hour's work\n";

/// The text of `name`, the last of `inside` its archive, in the zip at `path`.
fn text_on_disk(path: &Path, inside: &[&str], name: &str) -> String {
    let mut bytes = std::fs::read(path).unwrap();
    for name in inside.iter().chain([&name]) {
        let mut outer = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut inner = Vec::new();
        std::io::Read::read_to_end(&mut outer.by_name(name).unwrap(), &mut inner).unwrap();
        bytes = inner;
    }
    String::from_utf8(bytes).unwrap()
}

/// A member with a change that waits.
struct Waiting {
    /// The archives it is in, the one on disk first.
    names: &'static [&'static str],
    member: &'static str,
    how: String,
}

impl Waiting {
    fn top(&self, t: &Many) -> PathBuf {
        t.dir.join(self.names[0])
    }

    fn archive(&self, t: &Many) -> PathBuf {
        t.dir.join(self.names.iter().collect::<PathBuf>())
    }

    /// It has the edit and says so.
    fn is_pending(&self, t: &mut Many) {
        t.app.scan_archive_edits();
        let archive = self.archive(t);
        let said = t.app.flash_text().unwrap_or_default().to_string();
        assert_eq!(t.app.dirty_mounts(), [archive], "{}: {said:?}", self.how);
    }

    fn write(&self, t: &mut Many) -> String {
        t.app.state.note_flash_drawn();
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        t.app.flash_text().unwrap_or_default().to_string()
    }

    fn write_is_refused(&self, t: &mut Many) {
        let said = self.write(t);
        // What a terminal of 100 columns shows of it.
        let seen: String = said.chars().take(100).collect();
        for part in [
            "not written",
            "copy your changed files out",
            ":archive unmount",
        ] {
            assert!(seen.contains(part), "{}: {part}: {said:?}", self.how);
        }
        self.is_pending(t);
    }

    /// Write each archive into the one it is in, down to the disk.
    fn reaches_the_disk(&self, t: &mut Many) {
        for depth in (1..=self.names.len()).rev() {
            let at = t.walk(&self.names[..depth]);
            t.write_here();
            if depth > 1 {
                t.unmount(&at);
            }
        }
        let text = text_on_disk(&self.top(t), &self.names[1..], self.member);
        assert_eq!(text, EDIT, "{}", self.how);
    }

    /// The edited file copied to a folder on disk.
    fn is_saved_elsewhere(&self, t: &mut Many) {
        let to = t.dir.parent().unwrap().join("saved");
        std::fs::create_dir_all(&to).unwrap();
        let archive = self.archive(t);
        let fx = t.app.dispatch_command(&format!("cd {}", archive.display()));
        settle(&mut t.app, fx);
        let here = t.app.state.cur().listing.dir.clone();
        assert_eq!(here, archive, "{}: {:?}", self.how, t.app.flash_text());
        let paths = vec![archive.join(self.member)];
        let dest = to.clone();
        settle(
            &mut t.app,
            vec![Effect::FileOp(FileOp::Copy { paths, dest })],
        );
        let saved = std::fs::read_to_string(to.join(self.member)).ok();
        assert_eq!(
            saved.as_deref(),
            Some(EDIT),
            "{}: {:?}",
            self.how,
            t.app.flash_text()
        );
        std::fs::remove_dir_all(&to).unwrap();
    }
}

/// `check` with an edit that waits in an archive on disk, in one inside another, and in
/// one two deep. Each is in a folder of its own, and the column has left it.
fn each_deep(what: &str, check: impl Fn(&mut Many, &Waiting)) {
    let ways: [(&[&str], &str); 3] = [
        (&DEEP[..1], "README.md"),
        (&DEEP[1..], "inner.txt"),
        (&DEEP, "inner.txt"),
    ];
    for (names, member) in ways {
        many(|t| {
            t.dir.push("box");
            std::fs::create_dir(&t.dir).unwrap();
            build_deep(&t.dir);
            let how = format!("{what}, {} deep", names.len() - 1);
            let waiting = Waiting { names, member, how };
            let archive = t.walk(names);
            let copy = opened(&mut t.app, &archive, member);
            std::fs::write(copy, EDIT).unwrap();
            t.leave();
            waiting.is_pending(t);
            check(t, &waiting);
        });
    }
}

/// The effect a key of spyc's that takes `top` away has.
type Taken = fn(&Path) -> Effect;

/// What another program does with `top`.
type Takes = fn(&Path);

/// What the user asks of an outer archive while one inside it is read.
type Asked = fn(&mut Many, &Path) -> Vec<Effect>;

fn moved(from: &Path, dest: PathBuf) -> Effect {
    let paths = vec![from.to_path_buf()];
    Effect::FileOp(FileOp::Move { paths, dest })
}

fn removed(at: &Path) -> Effect {
    let paths = vec![at.to_path_buf()];
    Effect::Graveyard(GraveyardOp::Archive { paths })
}

/// spyc itself takes the archive, or a folder it is in: that is refused by the name of
/// the one to write, which can then be written.
#[test]
fn spyc_takes_no_archive_a_change_waits_in() {
    let ways: [(&str, Taken); 6] = [
        ("renamed", |top| moved(top, top.with_file_name("new.zip"))),
        ("moved", |top| {
            moved(top, top.ancestors().nth(2).unwrap().to_path_buf())
        }),
        ("renamed by %", |top| {
            let pairs = vec![(top.to_path_buf(), top.with_extension("old.zip"))];
            Effect::FileOp(FileOp::RenameEach {
                pairs,
                is_move: true,
            })
        }),
        ("removed", removed),
        ("folder renamed", |top| {
            let folder = top.parent().unwrap();
            moved(folder, folder.with_file_name("other"))
        }),
        ("folder removed", |top| removed(top.parent().unwrap())),
    ];
    for (what, taken) in ways {
        each_deep(what, |t, waiting| {
            let top = waiting.top(t);
            settle(&mut t.app, vec![taken(&top)]);
            let said = t.app.flash_text().unwrap_or_default().to_string();
            assert!(top.exists(), "{}: it went: {said:?}", waiting.how);
            let name = *waiting.names.last().unwrap();
            assert!(
                said.contains(name) && said.contains("unwritten changes"),
                "{}: {said:?}",
                waiting.how
            );
            waiting.is_pending(t);
            waiting.reaches_the_disk(t);
        });
    }
}

/// Put `bytes` where `top` is, as another file.
fn put(top: &Path, bytes: &[u8]) {
    let made = top.with_file_name("made");
    std::fs::write(&made, bytes).unwrap();
    std::fs::rename(made, top).unwrap();
}

/// Something spyc can't refuse takes the archive: no write says it wrote, the edit can
/// be copied out, and once the archive is back it is written.
#[test]
fn a_change_in_an_archive_taken_by_another_program_is_pending_until_it_is_back() {
    let ways: [(&str, Takes); 5] = [
        ("renamed", |top| {
            std::fs::rename(top, top.with_file_name("new.zip")).unwrap();
        }),
        ("removed", |top| std::fs::remove_file(top).unwrap()),
        ("folder renamed", |top| {
            let folder = top.parent().unwrap();
            std::fs::rename(folder, folder.with_file_name("other")).unwrap();
        }),
        // Between two disks a move is a copy and a removal.
        ("moved to another disk", |top| {
            std::fs::copy(top, top.with_file_name("new.zip")).unwrap();
            std::fs::remove_file(top).unwrap();
        }),
        ("replaced", |top| {
            let other = top.ancestors().nth(2).unwrap().join("z0.zip");
            put(top, &std::fs::read(other).unwrap());
        }),
    ];
    for (what, taken) in ways {
        each_deep(what, |t, waiting| {
            let top = waiting.top(t);
            let was = std::fs::read(&top).unwrap();
            taken(&top);
            waiting.write_is_refused(t);
            waiting.is_saved_elsewhere(t);
            let above = t.dir.parent().unwrap().to_path_buf();
            t.app.state.chdir(&above).unwrap();
            waiting.write_is_refused(t);
            std::fs::create_dir_all(top.parent().unwrap()).unwrap();
            put(&top, &was);
            waiting.reaches_the_disk(t);
        });
    }
}

/// `c` of another file of its name into its folder.
#[test]
fn a_change_in_an_archive_copied_over_is_pending() {
    each_deep("copied over", |t, waiting| {
        let top = waiting.top(t);
        let theirs = t.dir.parent().unwrap().join(waiting.names[0]);
        std::fs::copy(t.dir.parent().unwrap().join("z0.zip"), &theirs).unwrap();
        let paths = vec![theirs.clone()];
        let dest = t.dir.clone();
        settle(
            &mut t.app,
            vec![Effect::FileOp(FileOp::Copy { paths, dest })],
        );
        let now = std::fs::read(&top).unwrap();
        assert!(now == std::fs::read(&theirs).unwrap(), "premise");
        waiting.write_is_refused(t);
        assert!(std::fs::read(&top).unwrap() == now, "{}", waiting.how);
        waiting.is_saved_elsewhere(t);
    });
}

/// The outermost of three is where it was, and the one in the middle isn't what it was.
#[test]
fn a_change_two_deep_is_pending_when_the_one_in_the_middle_is_replaced() {
    many(|t| {
        build_deep(&t.dir);
        t.app.state.refresh_listing();
        let inner = t.walk(&DEEP);
        t.remove(&inner.join("inner.txt"));
        let middle = inner.parent().unwrap().to_path_buf();
        let source = t
            .app
            .state
            .mounts
            .get(&middle)
            .unwrap()
            .source()
            .to_path_buf();
        put(&source, &std::fs::read(t.at(0)).unwrap());
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        let said = t.app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("not written"), "{said:?}");
        assert!(t.app.mount_is_dirty(&inner), "{said:?}");
    });
}

/// With no change, the outer one is renamed: neither stays open.
#[test]
fn an_archive_goes_with_the_unchanged_ones_inside_it() {
    many(|t| {
        build_deep(&t.dir);
        t.app.state.refresh_listing();
        t.walk(&DEEP);
        t.leave();
        let top = t.dir.join(DEEP[0]);
        let to = t.dir.join("new.zip");
        settle(&mut t.app, vec![moved(&top, to.clone())]);
        assert!(to.exists(), "{:?}", t.app.flash_text());
        assert!(t.app.state.mounts.is_empty(), "{:?}", t.app.state.mounts);
    });
}

/// Another archive has the name of one that was read, extracted from and renamed: what
/// is read there is its own.
#[test]
fn an_archive_at_the_name_of_one_renamed_is_read_itself() {
    many(|t| {
        build_deep(&t.dir);
        t.app.state.refresh_listing();
        let inner = t.walk(&DEEP);
        let was = opened(&mut t.app, &inner, "inner.txt");
        assert_eq!(std::fs::read_to_string(was).unwrap(), "second member\n");
        t.leave();
        let top = t.dir.join(DEEP[0]);
        settle(&mut t.app, vec![moved(&top, t.dir.join("new.zip"))]);
        let made = t.dir.join("made.zip");
        let zip = |name: &str, body: Vec<u8>| {
            pressed::zip_of(&made, &[(name.to_string(), body)]);
            std::fs::read(&made).unwrap()
        };
        let bundle = zip("inner.txt", b"another's text\n".to_vec());
        let middle = zip("bundle.zip", bundle);
        std::fs::write(&top, zip("middle.zip", middle)).unwrap();
        t.app.state.refresh_listing();
        t.walk(&DEEP);
        let now = opened(&mut t.app, &inner, "inner.txt");
        assert_eq!(std::fs::read_to_string(now).unwrap(), "another's text\n");
    });
}

/// `outer.zip` with `bundle.zip` in its folder `sub`, open.
fn in_a_folder_of_the_outer(t: &mut Many) -> (PathBuf, PathBuf) {
    let bundle = std::fs::read(t.at(0)).unwrap();
    let outer = t.dir.join("outer.zip");
    pressed::zip_of(&outer, &[("sub/bundle.zip".into(), bundle)]);
    t.app.state.refresh_listing();
    let inner = t.walk(&["outer.zip", "sub", "bundle.zip"]);
    (outer, inner)
}

/// The folder an archive with a change is in, in its outer one, is removed there.
#[test]
fn a_folder_in_an_archive_stays_while_a_change_waits_in_one_there() {
    many(|t| {
        let (outer, inner) = in_a_folder_of_the_outer(t);
        t.remove(&inner.join("README.md"));
        t.walk(&["outer.zip"]);
        for taken in [
            removed(&outer.join("sub")),
            moved(&outer.join("sub"), outer.join("sub2")),
        ] {
            settle(&mut t.app, vec![taken]);
            let said = t.app.flash_text().unwrap_or_default().to_string();
            assert!(said.contains("bundle.zip: unwritten changes"), "{said:?}");
            assert_eq!(
                t.app.dirty_mounts(),
                std::slice::from_ref(&inner),
                "{said:?}"
            );
        }
    });
}

/// It was removed there first, and the archive in it is changed since.
#[test]
fn a_change_isnt_written_into_a_member_that_is_to_go() {
    many(|t| {
        let (outer, inner) = in_a_folder_of_the_outer(t);
        let copy = opened(&mut t.app, &inner, "README.md");
        t.walk(&["outer.zip"]);
        settle(&mut t.app, vec![removed(&outer.join("sub"))]);
        assert!(t.app.mount_is_dirty(&outer), "{:?}", t.app.flash_text());
        std::fs::write(copy, EDIT).unwrap();
        t.app.scan_archive_edits();
        t.app.state.chdir(&inner).unwrap();
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        let said = t.app.flash_text().unwrap_or_default().to_string();
        assert!(said.contains("not written"), "{said:?}");
        assert!(t.app.mount_is_dirty(&inner), "{said:?}");
    });
}

/// `R` on an archive that is open in another, with no change.
#[test]
fn an_open_archive_in_another_is_removed_as_a_member_of_it() {
    many(|t| {
        build_nested_zip(&t.dir.join("outer.zip"));
        t.app.state.refresh_listing();
        let inner = t.walk(&["outer.zip", "bundle.zip"]);
        t.walk(&["outer.zip"]);
        settle(&mut t.app, vec![removed(&inner)]);
        assert_eq!(row_names(&t.app), ["README.md"], "{:?}", t.app.flash_text());
        assert!(!t.mounted(&inner));
        t.write_here();
        assert!(!member_names(&t.dir.join("outer.zip")).contains(&"bundle.zip".into()));
    });
}

/// An archive inside another is being read for the first time: the outer one is
/// neither written, closed nor moved until that ends.
#[test]
fn the_outer_one_isnt_taken_while_one_inside_it_is_read() {
    let ways: [(&str, Asked); 3] = [
        ("written", |t, _| t.app.cmd_archive("write")),
        ("unmounted", |t, outer| t.app.unmount_archive(outer)),
        ("renamed", |_, outer| {
            vec![moved(outer, outer.with_file_name("new.zip"))]
        }),
    ];
    for (what, take) in ways {
        many(|t| {
            build_nested_zip(&t.dir.join("outer.zip"));
            t.app.state.refresh_listing();
            let outer = t.walk(&["outer.zip"]);
            if what == "written" {
                t.remove(&outer.join("README.md"));
            }
            let inner = outer.join("bundle.zip");
            t.app.state.focus_on_path(&inner);
            let extracting = t.app.apply(&Action::EnterOrDisplay).unwrap();
            let reading = t.hop(extracting);
            assert_eq!(reading.len(), 1, "premise: {reading:?}");
            t.leave();
            // The worker's read is over, and its outcome is yet to land.
            let mut landed = Vec::new();
            for effect in reading {
                let Some(Effect::Archive(op)) = t.app.screen_archive_effect(effect) else {
                    panic!("premise: a read");
                };
                landed.push(run_archive_op(op));
            }
            let fx = take(t, &outer);
            settle(&mut t.app, fx);
            let said = t.app.flash_text().unwrap_or_default().to_string();
            assert!(said.contains("being read"), "{what}: {said:?}");
            for outcome in landed {
                t.app.file_archive_outcome(outcome);
            }
            let (_, fx) = t.app.apply_archive_outcomes();
            settle(&mut t.app, fx);
            assert!(outer.exists() && t.mounted(&outer), "{what}");
            assert!(t.mounted(&inner) && t.has_its_bytes(&inner), "{what}");
            t.walk(&["outer.zip", "bundle.zip"]);
            t.remove(&inner.join("inner.txt"));
            t.write_here();
            t.app.scan_archive_edits();
            assert!(t.app.mount_is_dirty(&outer), "{what}");
        });
    }
}
