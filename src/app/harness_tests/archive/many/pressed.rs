//! Pressed by the checker of the ninth archive: archives in archives beside eight with
//! changes, reads that land together and a session of more than eight.

use super::super::navigation::build_nested_zip;
use super::*;

/// A zip at `path` with each of `inner` stored whole beside a README.
pub(super) fn zip_of(path: &Path, inner: &[(String, Vec<u8>)]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o644);
    w.start_file("README.md", opts).unwrap();
    w.write_all(b"# holds others\n").unwrap();
    for (name, bytes) in inner {
        w.start_file(name.as_str(), opts).unwrap();
        w.write_all(bytes).unwrap();
    }
    w.finish().unwrap();
}

impl Many {
    /// `Enter` on each of `names` in turn, from the directory.
    pub(super) fn walk(&mut self, names: &[&str]) -> PathBuf {
        self.leave();
        let mut at = self.dir.clone();
        for name in names {
            at.push(name);
            self.app.state.focus_on_path(&at);
            let fx = self.app.apply(&Action::EnterOrDisplay).unwrap();
            settle(&mut self.app, fx);
            let here = self.app.state.cur().listing.dir.clone();
            assert_eq!(here, at, "{:?}", self.app.flash_text());
        }
        at
    }

    pub(super) fn remove(&mut self, member: &Path) {
        self.app.state.focus_on_path(member);
        let fx = self.app.apply(&Action::RemovePrompt(None)).unwrap();
        assert!(fx.is_empty(), "it asks first: {fx:?}");
        let fx = self.app.handle_key(key('y')).unwrap();
        settle(&mut self.app, fx);
    }

    pub(super) fn mounted(&self, at: &Path) -> bool {
        self.app.state.mounts.get(at).is_some()
    }

    /// Whether the file an open archive is read from is there.
    pub(super) fn has_its_bytes(&self, at: &Path) -> bool {
        let mount = self.app.state.mounts.get(at).expect("mounted");
        mount.source().is_file()
    }
}

/// Change `bundle.zip` in `outer.zip`, look at eight others, come back and write it.
#[test]
fn a_changed_archive_inside_another_is_written_after_eight_others_opened() {
    many(|t| {
        build_nested_zip(&t.dir.join("outer.zip"));
        t.app.state.refresh_listing();
        let inner = t.walk(&["outer.zip", "bundle.zip"]);
        t.remove(&inner.join("inner.txt"));
        assert!(t.app.mount_is_dirty(&inner), "premise");
        for n in 0..MAX_MOUNTS {
            t.enter(n);
        }
        let outer = t.dir.join("outer.zip");
        println!(
            "outer mounted: {}, inner mounted: {}, its bytes there: {}, open: {}",
            t.mounted(&outer),
            t.mounted(&inner),
            t.has_its_bytes(&inner),
            t.app.state.mounts.len()
        );
        t.walk(&["outer.zip", "bundle.zip"]);
        assert!(t.app.mount_is_dirty(&inner), "the change went");
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        println!("said: {:?}", t.app.flash_text());
        assert!(!t.app.mount_is_dirty(&inner), "{:?}", t.app.flash_text());
        assert!(!row_names(&t.app).contains(&"inner.txt".to_string()));
    });
}

/// Twelve archives in one, each looked at and left.
#[test]
fn unchanged_archives_inside_another_go_as_others_open() {
    many(|t| {
        let bytes = std::fs::read(t.at(0)).unwrap();
        let inner: Vec<_> = (0..12)
            .map(|n| (format!("i{n}.zip"), bytes.clone()))
            .collect();
        zip_of(&t.dir.join("outer.zip"), &inner);
        t.app.state.refresh_listing();
        for (name, _) in &inner {
            t.walk(&["outer.zip", name]);
        }
        t.leave();
        for n in 0..4 {
            t.enter(n);
        }
        let open = t.app.state.mounts.len();
        println!("open: {open}");
        assert!(open <= MAX_MOUNTS + 1, "{open} are open");
    });
}

/// Three deep, with eight changed beside it: the innermost is changed and written, then
/// the one it is in.
#[test]
fn three_deep_beside_eight_changed_opens_and_is_written() {
    many(|t| {
        let middle = t.dir.join("middle.zip");
        build_nested_zip(&middle);
        let bytes = std::fs::read(&middle).unwrap();
        zip_of(&t.dir.join("top.zip"), &[("middle.zip".into(), bytes)]);
        t.change_all();
        t.app.state.refresh_listing();
        let inner = t.walk(&["top.zip", "middle.zip", "bundle.zip"]);
        assert_eq!(row_names(&t.app), ["deep/", "inner.txt"]);
        t.remove(&inner.join("inner.txt"));
        t.enter(NINTH);
        t.enter(NINTH + 1);
        for at in inner.ancestors().take(3) {
            println!("{}: mounted {}", at.display(), t.mounted(at));
        }
        t.walk(&["top.zip", "middle.zip", "bundle.zip"]);
        assert!(t.app.mount_is_dirty(&inner), "the change went");
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        assert!(!t.app.mount_is_dirty(&inner), "{:?}", t.app.flash_text());
        t.leave();
        let fx = t.app.unmount_archive(&inner);
        settle(&mut t.app, fx);
        assert!(!t.mounted(&inner), "{:?}", t.app.flash_text());
        let middle = t.walk(&["top.zip", "middle.zip"]);
        assert!(t.app.mount_is_dirty(&middle), "premise: the write is in it");
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        assert!(!t.app.mount_is_dirty(&middle), "{:?}", t.app.flash_text());
        assert_eq!(t.app.state.mounts.dirty_count(), MAX_MOUNTS + 1, "the top");
    });
}

/// Two reads that land in one drain, beside eight changed: the column is in an
/// archive that is open, and none of the changed ones went.
#[test]
fn two_reads_landing_together_leave_the_column_in_an_open_archive() {
    many(|t| {
        t.change_all();
        t.leave();
        let (a, b) = (t.at(NINTH), t.at(NINTH + 1));
        let mut fx = t.app.request_mount(&a, false);
        fx.extend(t.app.request_mount(&b, false));
        settle(&mut t.app, fx);
        let here = t.app.state.cur().listing.dir.clone();
        println!("in {}, open {:?}", here.display(), t.open());
        assert!(here == a || here == b, "{}", here.display());
        assert!(t.mounted(&here), "the column's archive isn't open");
        assert_eq!(row_names(&t.app).first().unwrap(), "src/");
        assert_eq!(t.app.state.mounts.dirty_count(), MAX_MOUNTS);
    });
}

/// The read of a ninth lands after the user went into another archive.
#[test]
fn a_read_landing_after_the_column_went_elsewhere_drops_nothing_changed() {
    many(|t| {
        t.change_all();
        let ninth = t.at(NINTH);
        t.app.state.focus_on_path(&ninth);
        let reading = t.app.apply(&Action::EnterOrDisplay).unwrap();
        t.enter(3);
        settle(&mut t.app, reading);
        let here = t.app.state.cur().listing.dir.clone();
        assert!(t.mounted(&here), "{}", here.display());
        assert_eq!(t.app.state.mounts.dirty_count(), MAX_MOUNTS);
    });
}
