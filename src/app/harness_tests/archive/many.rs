//! More archives open than `MAX_MOUNTS`: the one just opened stays, and so does
//! one with changes or with a column in it. Any other goes as the next one opens.

use super::*;
use crate::app::state::Side;
use crate::archive::mount::MAX_MOUNTS;

mod deeper;
mod editors;
mod moved;
mod pressed;
mod refused;
mod taken;

/// A directory of archives, `z0.zip` and on.
struct Many {
    app: App,
    dir: PathBuf,
}

fn many(test: impl FnOnce(&mut Many)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap().join("work");
        std::fs::create_dir(&dir).unwrap();
        for n in 0..MAX_MOUNTS + 5 {
            build_zip(&dir.join(format!("z{n}.zip")));
        }
        let mut app = App::test_app(dir.clone());
        app.state.refresh_listing();
        test(&mut Many { app, dir });
    });
}

impl Many {
    fn at(&self, n: usize) -> PathBuf {
        self.dir.join(format!("z{n}.zip"))
    }

    /// `Enter` on `zN.zip`, from the directory it is in.
    fn enter(&mut self, n: usize) {
        self.leave();
        let archive = self.at(n);
        self.app.state.focus_on_path(&archive);
        let fx = self.app.apply(&Action::EnterOrDisplay).unwrap();
        settle(&mut self.app, fx);
        assert_eq!(
            self.app.state.cur().listing.dir,
            archive,
            "z{n}.zip didn't open: {:?}",
            self.app.flash_text()
        );
        assert_eq!(row_names(&self.app).first().unwrap(), "src/");
        assert!(self.open().contains(&n), "z{n}.zip: {:?}", self.open());
    }

    fn leave(&mut self) {
        let side = self.app.state.focused_side();
        self.app.state.chdir_side(side, &self.dir).unwrap();
    }

    /// Enter `zN.zip` and remove a member of it.
    fn change(&mut self, n: usize) {
        self.enter(n);
        let archive = self.at(n);
        self.app.state.focus_on_path(&archive.join("README.md"));
        let fx = self.app.apply(&Action::RemovePrompt(None)).unwrap();
        assert!(fx.is_empty(), "it asks first: {fx:?}");
        let fx = self.app.handle_key(key('y')).unwrap();
        settle(&mut self.app, fx);
        assert!(self.app.mount_is_dirty(&archive), "premise: z{n} changed");
    }

    /// As many as may be open, each with a change, and no column in one.
    fn change_all(&mut self) {
        for n in 0..MAX_MOUNTS {
            self.change(n);
        }
        self.leave();
        assert_eq!(self.app.state.mounts.dirty_count(), MAX_MOUNTS, "premise");
    }

    fn archive_command(&mut self, n: usize, command: &str) {
        self.enter(n);
        let fx = self.app.cmd_archive(command);
        settle(&mut self.app, fx);
        assert!(!self.app.mount_is_dirty(&self.at(n)), "premise: {command}");
    }

    fn open(&self) -> Vec<usize> {
        (0..MAX_MOUNTS + 5)
            .filter(|n| self.app.state.mounts.get(&self.at(*n)).is_some())
            .collect()
    }
}

const NINTH: usize = MAX_MOUNTS;

#[test]
fn with_eight_changed_archives_open_a_ninth_and_a_tenth_open() {
    many(|t| {
        t.change_all();
        t.change(NINTH);
        t.enter(NINTH + 1);
        assert_eq!(t.open(), Vec::from_iter(0..=NINTH + 1), "none was dropped");
        assert_eq!(t.app.state.mounts.dirty_count(), MAX_MOUNTS + 1);
    });
}

/// Past the limit the table holds the changed ones and the last opened, however
/// many are opened.
#[test]
fn an_unchanged_archive_past_the_eighth_goes_as_the_next_opens() {
    many(|t| {
        t.change_all();
        for n in NINTH..NINTH + 5 {
            t.enter(n);
            let changed = 0..MAX_MOUNTS;
            assert_eq!(t.open(), Vec::from_iter(changed.chain([n])));
        }
    });
}

#[test]
fn once_changes_are_discarded_the_next_to_open_brings_the_count_back_to_eight() {
    many(|t| {
        t.change_all();
        t.change(NINTH);
        t.change(NINTH + 1);
        for n in [3, 1, 2] {
            t.archive_command(n, "discard");
        }
        t.enter(NINTH + 2);
        assert_eq!(t.open(), [0, 4, 5, 6, 7, 8, 9, 10], "1, 2 and 3 went");
    });
}

/// A write reads its archive again, which is an opening like any other.
#[test]
fn a_write_brings_the_count_back_to_eight() {
    many(|t| {
        t.change_all();
        t.enter(NINTH);
        t.archive_command(0, "write");
        assert_eq!(t.open(), Vec::from_iter(0..MAX_MOUNTS));
        t.enter(NINTH);
        assert_eq!(t.open(), Vec::from_iter(1..=NINTH), "the written one went");
    });
}

/// The second column opens the ninth, then a tenth. The one column `a` is in,
/// which has no changes, stays through both.
#[test]
fn a_ninth_opens_in_the_second_column_and_the_firsts_stays() {
    many(|t| {
        for n in 1..MAX_MOUNTS {
            t.change(n);
        }
        t.enter(0);
        let dir = t.dir.clone();
        t.app.open_second_commander_at(&dir);
        assert_eq!(t.app.state.focused_side(), Side::Right, "premise");
        for n in [NINTH, NINTH + 1] {
            t.enter(n);
            assert_eq!(t.open(), Vec::from_iter((0..MAX_MOUNTS).chain([n])));
        }
        assert_eq!(t.app.state.col(Side::Left).listing.dir, t.at(0));
    });
}

/// An archive inside another is read from the outer one's extracted copy. The outer
/// one stays as the inner one opens, though the column left it while that was read.
#[test]
fn opening_an_archive_inside_another_keeps_the_outer_one() {
    many(|t| {
        let outer = t.dir.join("outer.zip");
        super::navigation::build_nested_zip(&outer);
        let fx = t.app.request_mount(&outer, false);
        settle(&mut t.app, fx);
        for n in 1..MAX_MOUNTS {
            t.change(n);
        }
        t.leave();
        assert!(t.app.request_mount(&outer, false).is_empty(), "still open");
        assert_eq!(t.app.state.cur().listing.dir, outer, "premise");
        let inner = outer.join("bundle.zip");
        t.app.state.focus_on_path(&inner);
        let reading = t.app.apply(&Action::EnterOrDisplay).unwrap();
        t.leave();
        settle(&mut t.app, reading);
        assert!(t.app.state.mounts.get(&outer).is_some(), "the outer went");
        assert_eq!(t.app.state.cur().listing.dir, inner);
        assert_eq!(row_names(&t.app), ["deep/", "inner.txt"]);
        let mount = t.app.state.mounts.get(&inner).expect("mounted");
        assert!(mount.source().is_file(), "its bytes are gone");
    });
}
