//! What spyc does as an archive is taken from under work on it, and what it says of an
//! archive open inside another that holds the outer one up: that can be done.

use super::super::navigation::build_nested_zip;
use super::super::replaced::{OPENED, packed};
use super::*;
use crate::app::file_ops::{FileOp, run_file_op};
use crate::app::graveyard_ops::GraveyardOp;
use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};

/// The effect a key of spyc's that takes an archive away has.
type Taken = fn(&Path) -> Effect;

fn moved(from: &Path, dest: &Path) -> Effect {
    let paths = vec![from.to_path_buf()];
    let dest = dest.to_path_buf();
    Effect::FileOp(FileOp::Move { paths, dest })
}

fn each_renamed(pairs: &[(PathBuf, PathBuf)]) -> Effect {
    let (pairs, is_move) = (pairs.to_vec(), true);
    Effect::FileOp(FileOp::RenameEach { pairs, is_move })
}

fn removed(at: &Path) -> Effect {
    let paths = vec![at.to_path_buf()];
    Effect::Graveyard(GraveyardOp::Archive { paths })
}

impl Many {
    /// Do `effect`, and hand back what spyc says of it.
    fn run(&mut self, effect: Effect) -> String {
        self.app.state.note_flash_drawn();
        settle(&mut self.app, vec![effect]);
        self.app.flash_text().unwrap_or_default().to_string()
    }

    fn command(&mut self, command: &str) -> String {
        self.app.state.note_flash_drawn();
        let fx = self.app.dispatch_command(command).into_iter();
        let fx = fx
            .map(|effect| self.app.anchor_change_dir(effect))
            .collect();
        settle(&mut self.app, fx);
        self.app.settle_archive_edits();
        self.app.flash_text().unwrap_or_default().to_string()
    }

    /// `name` with three files, in a folder of its own.
    fn boxed(&mut self, name: &str) -> PathBuf {
        self.dir.push("box");
        std::fs::create_dir(&self.dir).unwrap();
        let archive = self.dir.join(name);
        std::fs::write(&archive, packed(name, OPENED)).unwrap();
        self.app.state.refresh_listing();
        archive
    }

    /// `outer.zip` with `sub/bundle.zip`, which was looked at.
    fn looked_at_in_sub(&mut self) -> (PathBuf, PathBuf) {
        let bundle = std::fs::read(self.at(0)).unwrap();
        let outer = self.dir.join("outer.zip");
        pressed::zip_of(&outer, &[("sub/bundle.zip".into(), bundle)]);
        self.app.state.refresh_listing();
        let inner = self.walk(&["outer.zip", "sub", "bundle.zip"]);
        self.walk(&["outer.zip"]);
        (outer, inner)
    }

    /// The copy of the three files of `archive` to `to`, started and yet to run.
    fn copy_started(&mut self, archive: &Path, to: &Path) -> FileOp {
        std::fs::create_dir(to).unwrap();
        let paths = OPENED.iter().map(|(name, _)| archive.join(name)).collect();
        let dest = to.to_path_buf();
        let copy = Effect::FileOp(FileOp::Copy { paths, dest });
        match self.app.screen_archive_effect(copy) {
            Some(Effect::FileOp(copy)) => copy,
            other => panic!("premise: a copy: {other:?}"),
        }
    }
}

/// `c` of all of an archive, and the archive or the folder it is in is taken while that
/// runs: every file arrives, and then the archive goes.
#[test]
fn an_archive_stays_until_what_is_copied_out_of_it_has_arrived() {
    let ways: [(&str, Taken); 4] = [
        ("removed", removed),
        ("renamed", |at| moved(at, &at.with_file_name("new"))),
        ("renamed by %", |at| {
            each_renamed(&[(at.to_path_buf(), at.with_file_name("new"))])
        }),
        ("its folder renamed", |at| {
            let folder = at.parent().unwrap();
            moved(folder, &folder.with_file_name("other"))
        }),
    ];
    let mut wrong = Vec::new();
    for name in ["pkg.tar.gz", "pkg.tar", "pkg.zip"] {
        for (how, taken) in ways {
            many(|t| {
                let archive = t.boxed(name);
                t.walk(&[name]);
                let to = t.dir.parent().unwrap().join("out");
                let copy = t.copy_started(&archive, &to);
                t.leave();
                let said = t.run(taken(&archive));
                if !(archive.exists() && said.contains(name) && said.contains("try again")) {
                    wrong.push(format!("{name} {how}: said {said:?}"));
                }
                drop(run_file_op(copy));
                let there = |(file, text): &&(&str, &str)| {
                    std::fs::read_to_string(to.join(file)).ok().as_deref() == Some(*text)
                };
                let arrived = OPENED.iter().filter(there).count();
                if arrived != OPENED.len() {
                    wrong.push(format!("{name} {how}: {arrived} files arrived"));
                }
                if archive.exists() {
                    let said = t.run(taken(&archive));
                    assert!(!archive.exists(), "{name} {how}: {said:?}");
                }
            });
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The files come out of one inside the archive that is taken.
#[test]
fn an_outer_archive_stays_while_files_are_copied_out_of_one_in_it() {
    many(|t| {
        let outer = t.dir.join("outer.zip");
        let bytes = packed("pkg.tar.gz", OPENED);
        pressed::zip_of(&outer, &[("pkg.tar.gz".into(), bytes)]);
        t.app.state.refresh_listing();
        let inner = t.walk(&["outer.zip", "pkg.tar.gz"]);
        let to = t.dir.join("out");
        let copy = t.copy_started(&inner, &to);
        t.walk(&["outer.zip"]);
        for taken in [
            removed(&outer),
            removed(&inner),
            moved(&inner, &outer.join("new.tar.gz")),
        ] {
            let said = t.run(taken);
            assert!(said.contains("pkg.tar.gz: try again"), "{said:?}");
        }
        drop(run_file_op(copy));
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), OPENED.len());
        let said = t.run(removed(&outer));
        assert!(!outer.exists(), "{said:?}");
    });
}

/// `y` reads the extracted copies too, on its own worker.
#[test]
fn a_yank_out_of_an_archive_removed_meanwhile_has_its_files() {
    many(|t| {
        let archive = t.boxed("pkg.tar.gz");
        t.walk(&["pkg.tar.gz"]);
        let sources = (OPENED.iter())
            .map(|(name, _)| YankSource::plain(archive.join(name)))
            .collect();
        let yank = Effect::Inventory(InventoryOp::Yank { sources });
        let Some(Effect::Inventory(yank)) = t.app.screen_archive_effect(yank) else {
            panic!("premise: a yank");
        };
        t.leave();
        let said = t.run(removed(&archive));
        assert!(!archive.exists(), "{said:?}");
        t.app.file_inventory_outcome(run_inventory_op(yank));
        t.app.apply_inventory_outcomes();
        let items = t.app.state.inventory.items().count();
        assert_eq!(items, OPENED.len(), "{:?}", t.app.flash_text());
    });
}

/// Every file of the staging trees, with what it holds.
fn staged(t: &Many) -> Vec<(PathBuf, String)> {
    let mut dirs = vec![t.dir.ancestors().nth(2).unwrap().join("state/archives")];
    let mut found = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let at = entry.path();
            if at.is_dir() {
                dirs.push(at);
            } else {
                let text = std::fs::read(&at).unwrap();
                found.push((at, String::from_utf8_lossy(&text).into_owned()));
            }
        }
    }
    found
}

/// #2777: opened and taken again and again at one path, an archive leaves the files of
/// one, and that is what an open one has.
#[test]
fn what_was_extracted_goes_once_another_archive_has_its_place() {
    let ways: [(&str, Taken); 2] = [
        ("removed", removed),
        ("renamed", |at| {
            let n = std::fs::read_dir(at.parent().unwrap()).unwrap().count();
            moved(at, &at.with_file_name(format!("was-{n}")))
        }),
    ];
    for (how, taken) in ways {
        many(|t| {
            let archive = t.boxed("pkg.tar.gz");
            for n in 0..5 {
                if n > 0 {
                    std::fs::write(&archive, packed("pkg.tar.gz", OPENED)).unwrap();
                    t.app.state.refresh_listing();
                }
                t.walk(&["pkg.tar.gz"]);
                let left = staged(t);
                assert_eq!(left.len(), OPENED.len(), "{how}, {n}: {left:?}");
                t.leave();
                let said = t.run(taken(&archive));
                assert!(!archive.exists(), "{how}, {n}: {said:?}");
            }
        });
    }
}

/// An agent told of a member's extracted copy may save there once the archive went:
/// spyc deletes none of that before it quits.
#[test]
fn a_save_in_what_an_archive_taken_left_stays_as_another_has_its_place() {
    many(|t| {
        let archive = t.boxed("pkg.tar.gz");
        t.walk(&["pkg.tar.gz"]);
        let (at, _) = staged(t).pop().unwrap();
        t.leave();
        t.run(removed(&archive));
        std::fs::write(&at, "an hour's work\n").unwrap();
        std::fs::write(&archive, packed("pkg.tar.gz", OPENED)).unwrap();
        t.app.state.refresh_listing();
        t.walk(&["pkg.tar.gz"]);
        let left = staged(t);
        let saved = left.iter().any(|(_, text)| text == "an hour's work\n");
        assert!(saved, "{left:?}");
    });
}

/// Do what `said` says of the archive that has to be unmounted.
fn do_as_told(t: &mut Many, said: &str) {
    if said.contains(":archive list") {
        t.command("archive list");
        let list = t.app.view.project_mut().pager.take().expect("the list");
        let lines: Vec<String> = list.lines.iter().map(ToString::to_string).collect();
        let named = |line: &&String| {
            let (at, _) = line.rsplit_once(": ").expect("a path, then what it is");
            said.contains(&*Path::new(at).file_name().unwrap().to_string_lossy())
        };
        let line = lines.iter().find(named);
        let line = line.unwrap_or_else(|| panic!("{said:?} names none of {lines:?}"));
        let (at, _) = line.rsplit_once(": ").unwrap();
        t.command(&format!("cd {at}"));
        t.command("archive unmount");
        return;
    }
    let told = said.split_once(":cd ").map(|(_, told)| told);
    let Some((at, then)) = told.and_then(|told| told.split_once(", then :")) else {
        panic!("nothing to do: {said:?}");
    };
    t.command(&format!("cd {at}"));
    t.command(then);
}

/// The row of a screen `cols` wide that has `part`, as drawn.
fn row_with(app: &mut App, cols: u16, part: &str) -> Option<String> {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, 24)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buffer = terminal.backend().buffer();
    let row = |y| {
        (0..cols)
            .map(|x| buffer[(x, y)].symbol())
            .collect::<String>()
    };
    let row = (0..24).map(row).find(|row| row.contains(part))?;
    Some(row.trim_end().to_string())
}

/// #2777: a message row is cut, never wrapped. All of what to do is on it, wherever the
/// column is and however long the path, and it leads to the write.
#[test]
fn what_holds_up_an_outer_archives_write_is_said_whole() {
    for (cols, long) in [(80, false), (100, false), (80, true), (100, true)] {
        for from in ["in it", "beside it", "above"] {
            let how = format!("{cols} columns, long: {long}, {from}");
            many(|t| {
                if long {
                    t.dir.push("a folder with a long name".repeat(4));
                    std::fs::create_dir(&t.dir).unwrap();
                    build_zip(&t.at(0));
                    t.app.state.chdir(&t.dir).unwrap();
                }
                let (outer, inner) = t.looked_at_in_sub();
                t.remove(&outer.join("README.md"));
                assert!(t.app.mount_is_dirty(&outer), "premise, {how}");
                let above = t.dir.parent().unwrap().to_path_buf();
                match from {
                    "in it" => {}
                    "beside it" => t.leave(),
                    _ => t.app.state.chdir(&above).unwrap(),
                }
                t.app.handle_resize(cols, 24);
                let said = t.command("archive write");
                let row = row_with(&mut t.app, cols, "bundle.zip");
                assert_eq!(row.as_deref(), Some(&*said), "{how}: cut");
                do_as_told(t, &said);
                assert!(!t.mounted(&inner), "{how}: {said:?}");
                let said = t.command("archive write");
                assert!(said.starts_with("wrote outer.zip"), "{how}: {said:?}");
            });
        }
    }
}

/// An archive is looked at, and the folder it is in is renamed or removed in the outer
/// one. That one can be written by doing what spyc says, wherever the column is.
#[test]
fn an_outer_archive_held_up_by_one_inside_is_written_as_told() {
    for remove in [false, true] {
        for from in ["in it", "beside it", "above"] {
            let how = format!("removed: {remove}, {from}");
            many(|t| {
                let (outer, inner) = t.looked_at_in_sub();
                let sub = outer.join("sub");
                t.run(if remove {
                    removed(&sub)
                } else {
                    moved(&sub, &outer.join("sub2"))
                });
                assert!(t.app.mount_is_dirty(&outer), "premise, {how}");
                let go = |t: &mut Many| match from {
                    "in it" => drop(t.walk(&["outer.zip"])),
                    "beside it" => t.leave(),
                    _ => {
                        let above = t.dir.parent().unwrap().to_path_buf();
                        t.app.state.chdir(&above).unwrap();
                    }
                };
                go(t);
                let mut said = t.command("archive write");
                if t.mounted(&inner) {
                    do_as_told(t, &said);
                    assert!(!t.mounted(&inner), "{how}: {said:?}");
                    let here = t.app.state.cur().listing.dir.clone();
                    assert_eq!(here, outer, "{how}: the nearest folder there is");
                    go(t);
                    said = t.command("archive write");
                }
                assert!(said.starts_with("wrote outer.zip"), "{how}: {said:?}");
                let names = member_names(&outer);
                assert!(!names.contains(&"sub/bundle.zip".into()), "{names:?}");
                assert_eq!(names.contains(&"sub2/bundle.zip".into()), !remove);
            });
        }
    }
}

/// `M` on an archive that was looked at, in the one it is in: by its new name, into a
/// folder there and with others.
#[test]
fn an_open_archive_in_another_is_renamed_as_a_member_of_it() {
    type Renamed = fn(&Path) -> (Effect, &'static str);
    let ways: [Renamed; 4] = [
        |outer| {
            let at = outer.join("sub/bundle.zip");
            (moved(&at, &outer.join("sub/new.zip")), "sub/new.zip")
        },
        |outer| (moved(&outer.join("sub/bundle.zip"), outer), "bundle.zip"),
        |outer| {
            let pairs = ["sub/bundle.zip", "README.md"]
                .map(|name| (outer.join(name), outer.join(format!("{name}.old"))));
            (each_renamed(&pairs), "sub/bundle.zip.old")
        },
        |outer| {
            let paths = vec![outer.join("README.md"), outer.join("sub/bundle.zip")];
            let dest = outer.join("sub");
            let effect = Effect::FileOp(FileOp::Move { paths, dest });
            (effect, "sub/bundle.zip")
        },
    ];
    for renamed in ways {
        many(|t| {
            let (outer, inner) = t.looked_at_in_sub();
            let (effect, name) = renamed(&outer);
            let said = t.run(effect);
            assert!(said.contains("renamed"), "{name}: {said:?}");
            assert!(!t.mounted(&inner), "{name}: {said:?}");
            t.write_here();
            let names = member_names(&outer);
            assert!(names.contains(&name.to_string()), "{names:?}");
            assert_eq!(names.len(), 2, "{names:?}");
        });
    }
}

/// A move that can't be done, out of the outer one or into the open one itself, closes
/// nothing.
#[test]
fn an_open_archive_that_cant_be_moved_stays_open() {
    many(|t| {
        let (outer, inner) = t.looked_at_in_sub();
        for dest in [t.dir.join("new.zip"), inner.join("x")] {
            for effect in [
                moved(&inner, &dest),
                each_renamed(&[(inner.clone(), dest.clone())]),
            ] {
                let said = t.run(effect);
                assert!(said.starts_with("archive: "), "{dest:?}: {said:?}");
                assert!(t.mounted(&inner), "{dest:?}: it was closed: {said:?}");
                assert!(!t.app.mount_is_dirty(&outer), "{dest:?}: {said:?}");
            }
        }
    });
}

/// With a change in it, it is neither closed nor renamed.
#[test]
fn a_changed_archive_in_another_isnt_renamed() {
    many(|t| {
        build_nested_zip(&t.dir.join("outer.zip"));
        t.app.state.refresh_listing();
        let inner = t.walk(&["outer.zip", "bundle.zip"]);
        t.remove(&inner.join("inner.txt"));
        let outer = t.walk(&["outer.zip"]);
        let said = t.run(moved(&inner, &outer.join("new.zip")));
        assert!(said.contains("bundle.zip: unwritten changes"), "{said:?}");
        assert_eq!(t.app.dirty_mounts(), [inner]);
    });
}
