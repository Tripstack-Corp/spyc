//! A folder copied out of an archive arrives with everything in it, or the copy
//! says what it left: by each key, out of each kind of archive.

use super::*;
use crate::app::file_ops::FileOp;

/// A member of an archive a test builds.
#[derive(Clone, Copy)]
enum M {
    File(&'static str, &'static str),
    Dir(&'static str),
    /// A folder of this mode.
    ModeDir(&'static str, u32),
    Link(&'static str, &'static str),
    /// A tar's hard link.
    Hard(&'static str, &'static str),
}

const KINDS: [&str; 3] = ["pkg.zip", "pkg.tar", "pkg.tar.gz"];

/// The archive at `path`, of the kind its name says, with each file stored as it is.
fn build(path: &Path, members: &[M]) {
    let name = path.to_string_lossy();
    if name.ends_with(".zip") {
        std::fs::write(path, zip_of(members)).unwrap();
    } else if name.ends_with(".gz") {
        let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        w.write_all(&tar_of(members)).unwrap();
        std::fs::write(path, w.finish().unwrap()).unwrap();
    } else {
        std::fs::write(path, tar_of(members)).unwrap();
    }
}

fn zip_of(members: &[M]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut w = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o644);
    for member in members {
        match *member {
            M::File(name, body) => {
                w.start_file(name, opts).unwrap();
                w.write_all(body.as_bytes()).unwrap();
            }
            M::Dir(name) => w.add_directory(name, opts).unwrap(),
            M::ModeDir(name, mode) => {
                w.add_directory(name, opts.unix_permissions(mode)).unwrap();
            }
            M::Link(name, to) => w.add_symlink(name, to, opts).unwrap(),
            M::Hard(..) => panic!("a zip has none"),
        }
    }
    w.finish().unwrap();
    buf.into_inner()
}

fn tar_of(members: &[M]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for member in members {
        let (name, body, kind, to) = match *member {
            M::File(name, body) => (name, body, tar::EntryType::Regular, ""),
            M::Dir(name) | M::ModeDir(name, _) => (name, "", tar::EntryType::Directory, ""),
            M::Link(name, to) => (name, "", tar::EntryType::Symlink, to),
            M::Hard(name, to) => (name, "", tar::EntryType::Link, to),
        };
        let mut h = tar::Header::new_gnu();
        // Set as bytes: the crate won't write an unsafe name.
        let gnu = h.as_gnu_mut().unwrap();
        gnu.name[..name.len()].copy_from_slice(name.as_bytes());
        gnu.linkname[..to.len()].copy_from_slice(to.as_bytes());
        h.set_size(body.len() as u64);
        h.set_mode(match *member {
            M::ModeDir(_, mode) => mode,
            _ => 0o644,
        });
        h.set_mtime(1_000_000);
        h.set_entry_type(kind);
        h.set_cksum();
        b.append(&h, body.as_bytes()).unwrap();
    }
    b.into_inner().unwrap()
}

/// Run `test` with the column at the root of the archive `name` of `members`,
/// changed on disk by `spoil` before it is opened, and an empty folder `out`
/// beside it.
fn opened_with<R>(
    name: &str,
    members: &[M],
    spoil: impl FnOnce(&Path),
    test: impl FnOnce(&mut Fixture) -> R,
) -> R {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let _cwd = CwdGuard;
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let archive = dir.join(name);
        build(&archive, members);
        spoil(&archive);
        std::fs::create_dir(dir.join("out")).unwrap();
        let mut app = App::test_app(dir.clone());
        mount_inline(&mut app, &archive, &tmp.path().join("staging"));
        let mut fx = Fixture { app, dir, archive };
        let done = test(&mut fx);
        let left: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("staging."))
            .collect();
        assert!(left.is_empty(), "spyc's own copies are left: {left:?}");
        done
    })
}

fn opened<R>(name: &str, members: &[M], test: impl FnOnce(&mut Fixture) -> R) -> R {
    opened_with(name, members, |_| {}, test)
}

/// What is under `root`: `a/`, `a/f=body` and `a/l->target`.
fn tree(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let at = path.strip_prefix(root).unwrap().display().to_string();
            if let Ok(to) = std::fs::read_link(&path) {
                out.push(format!("{at}->{}", to.display()));
            } else if path.is_dir() {
                out.push(format!("{at}/"));
                walk(root, &path, out);
            } else {
                let body = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
                out.push(format!("{at}={body}"));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

impl Fixture {
    fn out(&self) -> PathBuf {
        self.dir.join("out")
    }

    /// `c` of the row `name` of the folder in view, under the cursor, to `dest` in
    /// `out`.
    fn copy(&mut self, name: &str, dest: &str) {
        let dir = self.app.state.cur().listing.dir.clone();
        self.app.state.focus_on_path(&dir.join(name));
        self.copy_selected(dest);
    }

    fn copy_selected(&mut self, dest: &str) {
        let dest = self.out().join(dest).display().to_string();
        run_to(&mut self.app, "c", &dest);
    }

    fn told(&self) -> String {
        told(&self.app)
    }

    /// Change `member` as an agent does, by its copy, which this is.
    fn edit(&mut self, member: &str) -> PathBuf {
        let archive = self.archive.clone();
        let copy = super::super::replaced::opened(&mut self.app, &archive, member);
        press(&mut self.app, "q");
        std::fs::write(&copy, "edited").unwrap();
        self.app.scan_archive_edits();
        copy
    }

    /// The copy said it wasn't whole, naming each of `names`, and counted nothing
    /// as copied.
    fn assert_left(&self, names: &[&str], how: &str) {
        let told = self.told();
        assert!(!told.contains("copied 1"), "{how}: {told:?}");
        assert!(told.contains("not copied"), "{how}: {told:?}");
        for name in names {
            assert!(told.contains(name), "{how}: {name} isn't named: {told:?}");
        }
    }
}

/// A folder with a file, a folder of files and an empty one, beside a file, each
/// folder with a member of its own.
const STORED: [M; 7] = [
    M::Dir("in/"),
    M::File("in/a.txt", "a"),
    M::Dir("in/deep/"),
    M::File("in/deep/b.txt", "b"),
    M::Dir("in/deep/empty/"),
    M::File("inside.txt", "not in it"),
    M::File("top.txt", "top"),
];
const ITS_TREE: [&str; 5] = [
    "in/",
    "in/a.txt=a",
    "in/deep/",
    "in/deep/b.txt=b",
    "in/deep/empty/",
];

/// The same, known only by its files' names.
const IMPLIED: [M; 3] = [
    M::File("in/a.txt", "a"),
    M::File("in/deep/b.txt", "b"),
    M::File("top.txt", "top"),
];
const IMPLIED_TREE: [&str; 4] = ["in/", "in/a.txt=a", "in/deep/", "in/deep/b.txt=b"];

#[test]
fn a_folder_under_the_cursor_comes_out_whole() {
    for kind in KINDS {
        for (members, whole) in [(&STORED[..], &ITS_TREE[..]), (&IMPLIED, &IMPLIED_TREE)] {
            opened(kind, members, |fx| {
                fx.copy("in", "");
                assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
                assert!(fx.told().starts_with("copied 1 item(s)"), "{}", fx.told());
            });
        }
    }
}

/// A folder comes out with the mode the archive has for it, less the umask, as one on
/// disk is copied, and one it has none for as any new folder.
#[test]
fn a_folder_has_the_mode_the_archive_gives_it() {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
    let members = [
        M::ModeDir("shut/", 0o700),
        M::File("shut/a", "a"),
        M::ModeDir("shut/open/", 0o755),
        M::File("shut/open/b", "b"),
        M::File("shut/none/c", "c"),
        M::ModeDir("shut/locked/", 0o500),
        M::File("shut/locked/d", "d"),
    ];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            fx.copy("shut", "");
            assert!(fx.told().starts_with("copied 1 item(s)"), "{}", fx.told());
            for (at, mode) in [
                ("shut", 0o700),
                ("shut/open", 0o755),
                ("shut/none", 0o777),
                ("shut/locked", 0o700),
            ] {
                let control = fx.dir.join("control");
                let mut made = std::fs::DirBuilder::new();
                made.mode(mode).create(&control).unwrap();
                let has = |at: &Path| std::fs::metadata(at).unwrap().mode() & 0o7777;
                assert_eq!(has(&fx.out().join(at)), has(&control), "{kind}: {at}");
                std::fs::remove_dir(&control).unwrap();
            }
        });
    }
}

#[test]
fn a_folder_copied_to_a_new_name_is_whole_under_it() {
    for kind in KINDS {
        opened(kind, &IMPLIED, |fx| {
            fx.copy("in", "renamed");
            let whole = IMPLIED_TREE.map(|at| at.replacen("in", "renamed", 1));
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
        });
    }
}

#[test]
fn picked_folders_and_files_come_out_whole() {
    let members = [&STORED[..], &[M::File("other/c.txt", "c")]].concat();
    let whole = [&ITS_TREE[..], &["other/", "other/c.txt=c", "top.txt=top"]].concat();
    for kind in KINDS {
        opened(kind, &members, |fx| {
            let archive = fx.archive.clone();
            pick(&mut fx.app, &archive, &["in", "other", "top.txt"]);
            fx.copy_selected("");
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
            assert!(fx.told().starts_with("copied 3 item(s)"), "{}", fx.told());
        });
    }
}

#[test]
fn a_percent_copy_of_picked_folders_is_whole() {
    for kind in KINDS {
        opened(kind, &IMPLIED, |fx| {
            let archive = fx.archive.clone();
            pick(&mut fx.app, &archive, &["in", "top.txt"]);
            fx.copy_selected("%.bak");
            let mut whole = IMPLIED_TREE
                .map(|at| at.replacen("in", "in.bak", 1))
                .to_vec();
            whole.push("top.txt.bak=top".into());
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
        });
    }
}

#[test]
fn a_folder_in_a_folder_and_an_empty_one_come_out() {
    for kind in KINDS {
        opened(kind, &STORED, |fx| {
            let deep = fx.archive.join("in/deep");
            fx.app.state.chdir(deep.parent().unwrap()).unwrap();
            fx.copy("deep", "");
            fx.app.state.chdir(&deep).unwrap();
            fx.copy("empty", "");
            let whole = ["deep/", "deep/b.txt=b", "deep/empty/", "empty/"];
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
        });
    }
}

/// Some of the folder was read before, so it is extracted already.
#[test]
fn a_folder_partly_extracted_comes_out_whole() {
    opened("pkg.zip", &STORED, |fx| {
        fx.app.state.chdir(&fx.archive.join("in")).unwrap();
        fx.app.state.focus_on_path(&fx.archive.join("in/a.txt"));
        let effects = fx.app.apply(&Action::Take).unwrap();
        settle(&mut fx.app, effects);
        fx.app.state.chdir(&fx.archive).unwrap();
        fx.copy("in", "");
        assert_eq!(tree(&fx.out()), ITS_TREE, "{}", fx.told());
    });
}

/// Out of an archive in an archive, and of one with an archive in it, entered.
#[test]
fn a_nested_archive_and_its_folders_come_out() {
    opened("outer.zip", &IMPLIED, |fx| {
        let inner = zip_of(&IMPLIED);
        let mut w = zip::ZipWriter::new(std::fs::File::create(&fx.archive).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        w.start_file("sub/inner.zip", opts).unwrap();
        w.write_all(&inner).unwrap();
        w.finish().unwrap();
        let effects = fx.app.cmd_archive("unmount");
        settle(&mut fx.app, effects);
        let staging = fx.dir.join("staging");
        mount_inline(&mut fx.app, &fx.archive.clone(), &staging);
        let sub = fx.archive.join("sub");
        fx.app.state.chdir(&sub).unwrap();
        fx.app.state.focus_on_path(&sub.join("inner.zip"));
        let effects = fx.app.apply(&Action::EnterOrDisplay).unwrap();
        settle(&mut fx.app, effects);
        assert_eq!(
            fx.app.state.cur().listing.dir,
            sub.join("inner.zip"),
            "premise"
        );

        fx.copy("in", "");
        assert_eq!(tree(&fx.out()), IMPLIED_TREE, "{}", fx.told());
        std::fs::remove_dir_all(fx.out().join("in")).unwrap();

        // The archive itself, while it is open, and the folder that has it.
        fx.app.state.chdir(&sub).unwrap();
        fx.copy("inner.zip", "");
        let got = std::fs::read(fx.out().join("inner.zip"));
        assert_eq!(got.ok().as_ref(), Some(&inner), "{}", fx.told());
        fx.app.state.chdir(&fx.archive.clone()).unwrap();
        fx.copy("sub", "");
        let got = std::fs::read(fx.out().join("sub/inner.zip"));
        assert_eq!(got.ok(), Some(inner), "{}", fx.told());
    });
}

/// The open archive in an archive is a file there, and yanked as one.
#[test]
fn an_open_nested_archive_is_yanked() {
    opened("outer.zip", &IMPLIED, |fx| {
        super::super::navigation::build_nested_zip(&fx.archive);
        let effects = fx.app.cmd_archive("unmount");
        settle(&mut fx.app, effects);
        let staging = fx.dir.join("staging");
        mount_inline(&mut fx.app, &fx.archive.clone(), &staging);
        let bundle = fx.archive.join("bundle.zip");
        fx.app.state.focus_on_path(&bundle);
        let effects = fx.app.apply(&Action::EnterOrDisplay).unwrap();
        settle(&mut fx.app, effects);
        fx.app.state.chdir(&fx.archive.clone()).unwrap();
        fx.app.state.focus_on_path(&bundle);
        let effects = fx.app.apply(&Action::Take).unwrap();
        settle(&mut fx.app, effects);
        assert_eq!(fx.told(), "yanked 1 file(s) to inventory");
    });
}

/// Give the member `name` of the zip at `path` a compression spyc doesn't read.
fn unread(path: &Path, name: &str) {
    let mut raw = std::fs::read(path).unwrap();
    let at = raw
        .windows(46 + name.len())
        .position(|w| w.starts_with(b"PK\x01\x02") && w.ends_with(name.as_bytes()))
        .expect("its record");
    raw[at + 10] = 12;
    std::fs::write(path, raw).unwrap();
}

/// Change `body`, stored in the archive at `path`, without its checksum.
fn damage(path: &Path, body: &str) {
    let mut raw = std::fs::read(path).unwrap();
    let at = raw
        .windows(body.len())
        .position(|w| w == body.as_bytes())
        .expect("its bytes");
    raw[at] ^= 1;
    std::fs::write(path, raw).unwrap();
}

const HARD_TO_READ: [M; 3] = [
    M::File("in/good.txt", "all is well"),
    M::File("in/deep/bad.txt", "what it says"),
    M::File("top.txt", "top"),
];

#[test]
fn a_member_that_cant_be_read_is_named_and_the_rest_comes_out() {
    type Spoil = fn(&Path);
    let ways: [(&str, Spoil); 2] = [
        ("unread", |zip| unread(zip, "in/deep/bad.txt")),
        ("damaged", |zip| damage(zip, "what it says")),
    ];
    for (how, spoil) in ways {
        opened_with("pkg.zip", &HARD_TO_READ, spoil, |fx| {
            fx.copy("in", "");
            fx.assert_left(&["1 of 2", "in/deep/bad.txt"], how);
            let come = ["in/", "in/deep/", "in/good.txt=all is well"];
            assert_eq!(tree(&fx.out()), come, "{how}");

            // By itself, and picked beside another.
            fx.app.state.chdir(&fx.archive.join("in/deep")).unwrap();
            fx.copy("bad.txt", "alone.txt");
            fx.assert_left(&["in/deep/bad.txt"], how);
            assert!(!fx.out().join("alone.txt").exists(), "{how}");
        });
    }
}

/// The last member's bytes stop short, as a download cut off does.
#[test]
fn a_tar_cut_short_says_what_did_not_come() {
    let cut = |path: &Path| {
        let raw = std::fs::read(path).unwrap();
        let body = b"what it says";
        let at = raw.windows(body.len()).position(|w| w == body).unwrap();
        std::fs::write(path, &raw[..at + 4]).unwrap();
    };
    opened_with("pkg.tar", &HARD_TO_READ, cut, |fx| {
        fx.copy("in", "");
        fx.assert_left(&["in/deep/bad.txt"], "cut");
        assert!(!fx.out().join("in/deep/bad.txt").exists());
    });
    // A header in the middle is damaged: nothing past it is known.
    let header = |path: &Path| {
        let mut raw = std::fs::read(path).unwrap();
        let name = b"in/deep/bad.txt";
        let at = raw.windows(name.len()).position(|w| w == name).unwrap();
        raw[at + 148..at + 156].copy_from_slice(b"notasum\0");
        std::fs::write(path, raw).unwrap();
    };
    opened_with("pkg.tar", &HARD_TO_READ, header, |fx| {
        fx.copy("in", "");
        let told = fx.told();
        assert!(!told.starts_with("copied"), "{told:?}");
        assert!(told.contains("damaged"), "{told:?}");

        // Written back, it would have only what is before that.
        let mount = fx.app.state.mounts.get(&fx.archive).expect("mounted");
        let said = mount.warnings.join("; ");
        assert!(said.contains("damaged"), "{said:?}");
        let first = fx.app.state.cur().listing.entries[0].path.clone();
        fx.app.state.focus_on_path(&first);
        press(&mut fx.app, "R");
        let told = fx.told();
        assert!(
            told.contains("read-only") && told.contains("damaged"),
            "{told:?}"
        );
        assert!(!fx.app.mount_is_dirty(&fx.archive));
    });
}

#[test]
fn a_name_that_isnt_safe_and_a_link_out_are_named() {
    let members = [
        M::File("in/a.txt", "a"),
        M::File("in/../../evil.txt", "evil"),
        M::Link("in/out", "../../../etc"),
    ];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            fx.copy("in", "");
            fx.assert_left(&["2 of 3", "in/../../evil.txt", "in/out"], kind);
            assert_eq!(tree(&fx.out()), ["in/", "in/a.txt=a"], "{kind}");
            assert!(!fx.dir.join("evil.txt").exists(), "{kind}");
        });
    }
}

#[test]
fn a_hard_link_is_named() {
    let members = [M::File("in/a.txt", "a"), M::Hard("in/same.txt", "in/a.txt")];
    for kind in ["pkg.tar", "pkg.tar.gz"] {
        opened(kind, &members, |fx| {
            fx.copy("in", "");
            fx.assert_left(&["1 of 2", "in/same.txt"], kind);
        });
    }
}

#[test]
fn a_link_in_a_folder_comes_out_a_link() {
    let members = [
        M::File("in/a.txt", "a"),
        M::Link("in/l", "a.txt"),
        M::Link("in/up", "../top.txt"),
        M::File("top.txt", "top"),
    ];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            fx.copy("in", "");
            let whole = ["in/", "in/a.txt=a", "in/l->a.txt", "in/up->../top.txt"];
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
        });
    }
}

/// Two names that differ only in case, whose copies spyc keeps apart.
#[test]
#[cfg(target_os = "linux")]
fn names_that_differ_in_case_both_come_out() {
    let members = [M::File("in/README", "one"), M::File("in/readme", "two")];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            fx.copy("in", "");
            let whole = ["in/", "in/README=one", "in/readme=two"];
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
        });
    }
}

/// What a folder has with its changes pending is what the listing shows.
#[test]
fn a_folder_comes_out_as_it_is_listed() {
    for kind in KINDS {
        opened(kind, &STORED, |fx| {
            let inside = fx.archive.join("in");
            fx.app.state.chdir(&inside).unwrap();
            // One edited, one renamed with its folder, one brought in, one removed.
            fx.edit("in/a.txt");
            fx.app.state.focus_on_path(&inside.join("deep"));
            run_to(&mut fx.app, "M", "low");
            std::fs::write(fx.dir.join("new.txt"), "new").unwrap();
            settle(
                &mut fx.app,
                vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
                    paths: vec![fx.dir.join("new.txt")],
                    dest: inside.clone(),
                })],
            );
            fx.app.state.chdir(&fx.archive.clone()).unwrap();
            fx.copy("in", "");
            let whole = [
                "in/",
                "in/a.txt=edited",
                "in/low/",
                "in/low/b.txt=b",
                "in/low/empty/",
                "in/new.txt=new",
            ];
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());

            fx.app.state.chdir(&inside).unwrap();
            fx.app.state.focus_on_path(&inside.join("low"));
            let effects = press(&mut fx.app, "ddy");
            settle(&mut fx.app, effects);
            fx.app.state.chdir(&fx.archive.clone()).unwrap();
            std::fs::remove_dir_all(fx.out().join("in")).unwrap();
            fx.copy("in", "");
            let whole = ["in/", "in/a.txt=edited", "in/new.txt=new"];
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
        });
    }
}

/// The copy the user changed has gone: the archive's own text isn't it.
#[test]
fn an_edited_member_whose_copy_went_is_named() {
    opened("pkg.zip", &STORED, |fx| {
        let copy = fx.edit("in/a.txt");
        std::fs::remove_file(copy).unwrap();
        fx.copy("in", "");
        fx.assert_left(&["1 of 2", "in/a.txt"], "gone");
        assert!(!fx.out().join("in/a.txt").exists());
    });
}

/// An archive another program changed since it was opened gives nothing.
#[test]
fn a_folder_of_an_archive_changed_on_disk_leaves_nothing() {
    opened("pkg.zip", &STORED, |fx| {
        build(&fx.archive, &IMPLIED);
        fx.copy("in", "");
        assert!(fx.told().contains("changed on disk"), "{}", fx.told());
        assert!(tree(&fx.out()).is_empty(), "{:?}", tree(&fx.out()));
    });
}

/// Several to a name that is no folder fail as they do on disk, though all but
/// one can't be read.
#[test]
fn several_to_a_new_name_make_nothing() {
    let spoil = |zip: &Path| unread(zip, "in/deep/bad.txt");
    opened_with("pkg.zip", &HARD_TO_READ, spoil, |fx| {
        fx.app.state.chdir(&fx.archive.clone()).unwrap();
        let archive = fx.archive.clone();
        pick(&mut fx.app, &archive, &["in", "top.txt"]);
        fx.copy_selected("no-such");
        assert!(fx.told().contains("it isn't a folder"), "{}", fx.told());
        assert!(tree(&fx.out()).is_empty(), "{:?}", tree(&fx.out()));
    });
}

/// More members than spyc lists: what the folder hasn't isn't known.
#[test]
fn a_folder_of_a_listing_cut_off_says_so() {
    let names: Vec<&'static str> = (0..1005)
        .map(|n| &*Box::leak(format!("in/f{n:04}").into_boxed_str()))
        .collect();
    let mut members = vec![M::Dir("in/")];
    members.extend(names.iter().map(|name| M::File(name, "x")));
    opened("pkg.zip", &members, |fx| {
        fx.copy("in", "");
        let told = fx.told();
        assert!(!told.starts_with("copied"), "{told:?}");
        assert!(told.contains("max_entries"), "{told:?}");
    });
}

/// A move out says what to do, and a yank that a folder isn't a file: neither
/// makes or counts one.
#[test]
fn a_move_out_and_a_yank_of_a_folder_are_refused() {
    for kind in KINDS {
        opened(kind, &STORED, |fx| {
            fx.app.state.focus_on_path(&fx.archive.join("in"));
            let out = fx.out().display().to_string();
            run_to(&mut fx.app, "M", &out);
            assert!(fx.told().contains("copy, then delete"), "{}", fx.told());
            assert_eq!(tree(&fx.out()), Vec::<String>::new());

            fx.app.state.focus_on_path(&fx.archive.join("in"));
            let effects = fx.app.apply(&Action::Take).unwrap();
            settle(&mut fx.app, effects);
            assert!(fx.told().contains("not a regular file"), "{}", fx.told());
            assert_eq!(fx.app.state.inventory.items().count(), 0);
        });
    }
}

/// The archive is what the files come from: a link to it, and its own name.
#[test]
fn a_copy_out_that_leads_onto_the_archive_is_refused() {
    for kind in KINDS {
        let itself = [&STORED[..], &[M::File(kind, "a member")]].concat();
        opened(kind, &itself, |fx| {
            let was = std::fs::read(&fx.archive).unwrap();
            let out = fx.out();
            std::fs::create_dir(out.join("in")).unwrap();
            std::os::unix::fs::symlink(&fx.archive, out.join("in/a.txt")).unwrap();
            std::os::unix::fs::symlink(&fx.archive, out.join("top.txt")).unwrap();
            for (name, dest) in [("in", ""), ("top.txt", ""), (kind, "..")] {
                fx.copy(name, dest);
                let told = fx.told();
                assert!(!told.contains("copied 1"), "{kind} {name}: {told}");
                assert!(told.contains("its own source"), "{kind} {name}: {told}");
                assert!(
                    std::fs::read(&fx.archive).unwrap() == was,
                    "{kind} {name}: {told}"
                );
            }
        });
    }
}

/// `c` of the selection to `dest` in `out`, as the loop runs it.
fn copy_by_its_worker(fx: &mut Fixture, dest: &str) {
    let mut effects = press(&mut fx.app, "c");
    let dest_there = fx.out().join(dest).display().to_string();
    effects.extend(press(&mut fx.app, &dest_there));
    effects.extend(press_enter(&mut fx.app));
    for effect in effects {
        match fx.app.screen_archive_effect(effect) {
            Some(Effect::FileOp(op)) => fx.app.spawn_file_op(op),
            other => panic!("{other:?}"),
        }
    }
    let wait = std::time::Duration::from_millis(1);
    crate::patience::until("the copy", wait, || fx.app.apply_file_outcomes().0);
}

/// With five files picked, one of which can't be read, and why: `3.txt`.
fn five_picked(test: impl Fn(&mut Fixture, &str)) {
    type Spoil = fn(&Path);
    let ways: [(&str, Spoil); 2] = [
        ("encrypted or unsupported compression", |zip| {
            unread(zip, "3.txt");
        }),
        ("checksum", |zip| damage(zip, "number three")),
    ];
    let members = [
        M::File("1.txt", "one"),
        M::File("2.txt", "two"),
        M::File("3.txt", "number three"),
        M::File("4.txt", "four"),
        M::File("5.txt", "five"),
    ];
    let names = ["1.txt", "2.txt", "3.txt", "4.txt", "5.txt"];
    for (why, spoil) in ways {
        opened_with("pkg.zip", &members, spoil, |fx| {
            pick(&mut fx.app, &fx.archive.clone(), &names);
            test(fx, why);
        });
    }
}

#[test]
fn one_unreadable_file_of_five_is_named_and_stays_picked() {
    five_picked(|fx, why| {
        fx.copy_selected("");
        fx.assert_left(&["1 of 5", "3.txt", why], "c");
        assert_eq!(tree(&fx.out()).len(), 4, "{}", fx.told());
    });
    five_picked(|fx, why| {
        copy_by_its_worker(fx, "");
        fx.assert_left(&["1 of 5", "3.txt", why], "c");
        let picks: Vec<_> = fx.app.state.cur().picks.iter().cloned().collect();
        assert_eq!(picks, [fx.archive.join("3.txt")], "{}", fx.told());
    });
}

/// What reads the others goes on without it: a pipe to the pane, a listing and the
/// files' types.
#[test]
fn one_unreadable_file_of_five_leaves_the_others_read() {
    five_picked(|fx, why| {
        let picked = fx.app.state.selection_paths();
        let paths: Vec<PathBuf> = picked.into_iter().map(Path::to_path_buf).collect();
        assert_eq!(paths.len(), 5, "premise");
        let ops = [
            FileOp::LongList {
                paths: paths.clone(),
                title: "a listing".to_string(),
            },
            FileOp::FileType { paths },
        ];
        for op in ops {
            settle(&mut fx.app, vec![Effect::FileOp(op)]);
            let pager = fx.app.view.project_mut().pager.take();
            let lines = pager
                .unwrap_or_else(|| panic!("{why}: {}", fx.told()))
                .lines;
            let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
            for name in ["1.txt", "2.txt", "3.txt", "4.txt", "5.txt"] {
                let of_it = text.iter().filter(|line| line.contains(name));
                assert_eq!(of_it.count(), 1, "{why}: {name}: {text:#?}");
            }
        }
        let picked = fx.app.state.selection_paths();
        let paths: Vec<PathBuf> = picked.into_iter().map(Path::to_path_buf).collect();
        let piped = FileOp::PipeContent {
            use_inventory: false,
            inventory_ids: Vec::new(),
            paths,
        };
        settle(&mut fx.app, vec![Effect::FileOp(piped)]);
        assert!(!fx.told().contains("archive"), "{why}: {}", fx.told());
    });
}

#[test]
fn an_unreadable_file_of_five_yanked_is_named_and_stays_picked() {
    five_picked(|fx, why| {
        let bad = fx.archive.join("3.txt");
        let effects = fx.app.apply(&Action::Take).unwrap();
        settle(&mut fx.app, effects);
        for said in ["1 of 5 not yanked", "3.txt", why] {
            assert!(fx.told().contains(said), "{said}: {}", fx.told());
        }
        assert_eq!(fx.app.state.inventory.items().count(), 4);
        assert!(fx.app.state.cur().picks.contains(&bad));

        // By itself.
        fx.app.state.cur_mut().picks.clear();
        fx.app.state.focus_on_path(&bad);
        let effects = fx.app.apply(&Action::Take).unwrap();
        settle(&mut fx.app, effects);
        for said in ["3.txt", why] {
            assert!(fx.told().contains(said), "alone, {said}: {}", fx.told());
        }
    });
}

/// Of several copied out, the ones that arrived whole are done with.
#[test]
fn the_picks_of_what_was_left_come_back() {
    let members = [&HARD_TO_READ[..], &[M::File("other/c.txt", "c")]].concat();
    let spoil = |zip: &Path| unread(zip, "in/deep/bad.txt");
    for dest in ["", "%.bak"] {
        opened_with("pkg.zip", &members, spoil, |fx| {
            let archive = fx.archive.clone();
            pick(&mut fx.app, &archive, &["in", "other", "top.txt"]);
            copy_by_its_worker(fx, dest);
            fx.assert_left(&["1 of 4", "in/deep/bad.txt"], dest);
            let picked: Vec<_> = fx.app.state.cur().picks.iter().cloned().collect();
            assert_eq!(picked, [archive.join("in")], "{dest}: {}", fx.told());
        });
    }
}

/// Two folders' files of one name go to one place. The archive's own paths are said,
/// never those of the files spyc made to copy from.
#[test]
fn the_second_of_two_of_one_name_is_skipped_and_the_rest_comes_out() {
    let members = [
        M::File("in/a.txt", "in"),
        M::File("low/a.txt", "low"),
        M::File("z.txt", "z"),
    ];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            let paths = ["in/a.txt", "low/a.txt", "z.txt"].map(|at| fx.archive.join(at));
            let copy = FileOp::Copy {
                paths: paths.to_vec(),
                dest: fx.out(),
            };
            settle(&mut fx.app, vec![Effect::FileOp(copy)]);
            assert_eq!(tree(&fx.out()), ["a.txt=in", "z.txt=z"], "{kind}");
            let named = format!("{kind}/low/a.txt");
            fx.assert_left(&["1 not copied", &named, "in/a.txt"], kind);
            assert!(!fx.told().contains("staging"), "{kind}: {}", fx.told());
        });
    }
}

/// `A` and `a` in a folder, and as two rows that are picked, where the disk ignores case:
/// the second is skipped with all it holds.
#[test]
#[cfg(target_os = "macos")]
fn two_folders_that_are_one_on_the_disk_are_not_mixed() {
    let members = [
        M::File("in/A/x", "upper"),
        M::File("in/A/upper", "upper"),
        M::File("in/a/x", "lower"),
        M::File("in/a/lower", "lower"),
        M::File("in/z", "z"),
    ];
    let whole = ["A/", "A/upper=upper", "A/x=upper", "z=z"];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            fx.copy("in", "");
            let held: Vec<_> = tree(&fx.out().join("in"));
            assert_eq!(held, whole, "{kind}: {}", fx.told());
            fx.assert_left(&["2 of 5", "in/a/x", "in/a/lower"], kind);
            std::fs::remove_dir_all(fx.out().join("in")).unwrap();

            let folder = fx.archive.join("in");
            fx.app.state.chdir(&folder).unwrap();
            pick(&mut fx.app, &folder, &["A", "a", "z"]);
            copy_by_its_worker(fx, "");
            assert_eq!(tree(&fx.out()), whole, "{kind}: {}", fx.told());
            fx.assert_left(&["2 of 5", "in/a/x", "in/a/lower"], kind);
            let picked: Vec<_> = fx.app.state.cur().picks.iter().cloned().collect();
            assert_eq!(picked, [folder.join("a")], "{kind}: {}", fx.told());
        });
    }
}

/// An empty one is counted as what it is named as.
#[test]
#[cfg(target_os = "macos")]
fn an_empty_folder_that_is_skipped_is_said() {
    let members = [M::Dir("in/A/"), M::Dir("in/a/"), M::File("in/z", "z")];
    for kind in KINDS {
        opened(kind, &members, |fx| {
            fx.copy("in", "");
            fx.assert_left(&["1 of 2 files", "in/a "], kind);
            assert_eq!(tree(&fx.out()), ["in/", "in/A/", "in/z=z"], "{kind}");
        });
    }
}

/// More than a message names, where the disk ignores case: the event log has them all.
#[test]
#[cfg(target_os = "macos")]
fn all_that_didnt_come_out_can_be_read_in_the_event_log() {
    let members = [
        M::File("in/a.txt", "x"),
        M::File("in/A.txt", "x"),
        M::File("in/b.txt", "x"),
        M::File("in/B.txt", "x"),
        M::File("in/c.txt", "x"),
        M::File("in/C.txt", "x"),
        M::File("in/d.txt", "x"),
        M::File("in/D.txt", "x"),
    ];
    opened("pkg.zip", &members, |fx| {
        fx.copy("in", "");
        fx.assert_left(&["4 of 8", "1 more"], "a zip");
        let log = &mut fx.app.state.events;
        let pending = log.take_pending();
        log.keep(pending);
        let noted: String = log.iter().map(|e| e.text.as_str()).collect();
        for name in ["a", "b", "c", "d"] {
            let at = |name: &str| noted.contains(&format!("in/{name}.txt"));
            assert!(at(name) || at(&name.to_uppercase()), "{noted}");
        }
    });
}
