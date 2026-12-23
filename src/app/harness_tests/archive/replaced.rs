//! An archive another program changes on disk while spyc holds changes to it:
//! the write is refused (#2544). What the other program put there stays, the
//! changes stay pending, and spyc says what to do.

use super::*;
use crate::app::archive_ops::MaterializeThen;
use crate::app::file_ops::PagerDest;

pub(super) type Members<'a> = &'a [(&'a str, &'a str)];

pub(super) const OPENED: Members = &[
    ("a.txt", "original a\n"),
    ("b.txt", "original b\n"),
    ("c.txt", "original c\n"),
];

/// What another program makes of the archive, and what it holds then.
const REPLACED: &[(&str, Members)] = &[
    (
        "rebuilt in another order",
        &[
            ("c.txt", "original c\n"),
            ("b.txt", "original b\n"),
            ("a.txt", "original a\n"),
        ],
    ),
    (
        "a member added",
        &[
            ("a.txt", "original a\n"),
            ("b.txt", "original b\n"),
            ("c.txt", "original c\n"),
            ("new.txt", "theirs\n"),
        ],
    ),
    (
        "the edited member replaced by one as long",
        &[
            ("a.txt", "replaced a\n"),
            ("b.txt", "original b\n"),
            ("c.txt", "original c\n"),
        ],
    ),
    (
        "another member replaced by one as long",
        &[
            ("a.txt", "original a\n"),
            ("b.txt", "original b\n"),
            ("c.txt", "replaced c\n"),
        ],
    ),
    (
        "another member given a name as long",
        &[
            ("a.txt", "original a\n"),
            ("b.txt", "original b\n"),
            ("d.txt", "original c\n"),
        ],
    ),
];

pub(super) const NAMES: &[&str] = &["pkg.zip", "pkg.tar", "pkg.tar.gz", "pkg.tar.zst"];

/// The bytes of an archive of `members`, in the format `name` says.
pub(super) fn packed(name: &str, members: Members) -> Vec<u8> {
    if name == "pkg.zip" {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (member, body) in members {
            zip.start_file(*member, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        return zip.finish().unwrap().into_inner();
    }
    let mut tar = tar::Builder::new(Vec::new());
    for (member, body) in members {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_000_000);
        tar.append_data(&mut h, member, body.as_bytes()).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    if name == "pkg.tar" {
        return tar;
    }
    if name == "pkg.tar.zst" {
        return zstd::stream::encode_all(&tar[..], 0).unwrap();
    }
    // Stored, so that as many bytes in it are as many on disk.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap()
}

/// Put `bytes` at `path` as another program does: a new file moved over the
/// old one, with the old one's modification time when `same_time`.
pub(super) fn replace(path: &Path, bytes: &[u8], same_time: bool) {
    let was = std::fs::metadata(path).unwrap().modified().unwrap();
    let new = path.with_file_name("new.tmp");
    std::fs::write(&new, bytes).unwrap();
    if same_time {
        let file = std::fs::File::options().write(true).open(&new).unwrap();
        file.set_modified(was).unwrap();
    }
    std::fs::rename(&new, path).unwrap();
}

/// `name` mounted as the user enters it: `check` gets the archive's address
/// and where its bytes are. `nested`: it is a member of `outer.zip`.
pub(super) fn entered(name: &str, nested: bool, check: impl FnOnce(&mut App, &Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    crate::state::with_state_root(&dir.join("state"), || {
        let bytes = packed(name, OPENED);
        let mut app = App::test_app(dir.clone());
        let archive = if nested {
            let outer = dir.join("outer.zip");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&outer).unwrap());
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&bytes).unwrap();
            zip.finish().unwrap();
            let fx = app.request_mount(&outer, false);
            settle(&mut app, fx);
            let at = outer.join(name);
            let then = MaterializeThen::Mount {
                at: at.clone(),
                then: None,
            };
            let fx = app.open_member(&at, then);
            settle(&mut app, fx);
            at
        } else {
            let archive = dir.join(name);
            std::fs::write(&archive, &bytes).unwrap();
            let fx = app.request_mount(&archive, false);
            settle(&mut app, fx);
            archive
        };
        let mount = app.state.mounts.get(&archive).expect("mounted");
        let source = mount.source().to_path_buf();
        check(&mut app, &archive, &source);
    });
}

/// Open `member` in the pager, and return where its extracted copy is, or
/// would be.
pub(super) fn opened(app: &mut App, archive: &Path, member: &str) -> PathBuf {
    let at = archive.join(member);
    let then = MaterializeThen::OpenPager(PagerDest::Overlay { scroll: None });
    let fx = app.open_member(&at, then);
    settle(app, fx);
    let mount = app.state.mounts.get(archive).expect("mounted");
    mount.bytes_at(&at).expect("a member")
}

/// [`entered`], the archive's `a.txt` changed by an agent.
fn with_an_edit(name: &str, nested: bool, check: impl FnOnce(&mut App, &Path, &Path)) {
    entered(name, nested, |app, archive, source| {
        let copy = opened(app, archive, "a.txt");
        assert!(copy.exists(), "premise: {name}'s a.txt was extracted");
        std::fs::write(copy, "changed by an agent\n").unwrap();
        check(app, archive, source);
    });
}

/// The write was refused: the file still holds `theirs`, the change is still
/// pending, and spyc says so and what to do.
fn assert_refused(app: &App, archive: &Path, source: &Path, theirs: &[u8], how: &str) {
    let said = app.flash_text().unwrap_or_default().to_string();
    assert!(
        std::fs::read(source).unwrap() == theirs,
        "{how}: the write replaced what another program put there: {said:?}"
    );
    let mount = app.state.mounts.get(archive).expect("still mounted");
    assert_eq!(mount.journal.counts().badge(), "~1", "{how}: {said:?}");
    assert!(
        said.contains("NOT written") && said.contains(":archive unmount"),
        "{how}: it doesn't say what to do: {said:?}"
    );
}

/// Whatever another program made of the archive since spyc opened it, and
/// even one that has its size and time: nothing of either's is lost.
#[test]
fn a_write_over_an_archive_replaced_on_disk_is_refused() {
    for nested in [false, true] {
        for name in NAMES {
            for (what, members) in REPLACED {
                for same_time in [false, true] {
                    with_an_edit(name, nested, |app, archive, source| {
                        let how = format!("{name}, nested {nested}, same time {same_time}, {what}");
                        let theirs = packed(name, members);
                        replace(source, &theirs, same_time);
                        let fx = app.cmd_archive("write");
                        settle(app, fx);
                        assert_refused(app, archive, source, &theirs, &how);
                    });
                }
            }
        }
    }
}

/// The same for one replaced while the write runs, once the new archive is
/// packed and before it takes the old one's place; and for one added to in
/// place then.
#[test]
fn a_write_whose_archive_is_replaced_while_it_runs_is_refused() {
    for name in NAMES {
        for in_place in [false, true] {
            with_an_edit(name, false, |app, archive, source| {
                let theirs = packed(name, REPLACED[1].1);
                let (at, bytes) = (source.to_path_buf(), theirs.clone());
                crate::archive::write::once_packed(move || {
                    if in_place {
                        std::fs::write(&at, bytes).unwrap();
                    } else {
                        replace(&at, &bytes, true);
                    }
                });
                let fx = app.cmd_archive("write");
                settle(app, fx);
                let how = format!("{name}, in place {in_place}");
                assert_refused(app, archive, source, &theirs, &how);
            });
        }
    }
}

/// A zip another program made a program of, as a self-extracting archive is,
/// has the members spyc read, each further on: a write would drop what is
/// before them.
#[test]
fn a_write_over_a_zip_with_a_program_put_before_it_is_refused() {
    with_an_edit("pkg.zip", false, |app, archive, source| {
        let mut theirs = b"#!/bin/sh\nexec unzip \"$0\"\n".to_vec();
        theirs.extend(packed("pkg.zip", OPENED));
        replace(source, &theirs, true);
        let fx = app.cmd_archive("write");
        settle(app, fx);
        assert_refused(app, archive, source, &theirs, "a program put before it");
    });
}

/// Another program writes a member as long over the old one while the write
/// runs, in the same file, and gives that its old time: its change time alone
/// says so.
#[test]
fn a_write_whose_archive_is_rewritten_with_its_old_time_while_it_runs_is_refused() {
    for name in ["pkg.zip", "pkg.tar", "pkg.tar.gz"] {
        with_an_edit(name, false, |app, archive, source| {
            let theirs = packed(name, REPLACED[3].1);
            let old = std::fs::metadata(source).unwrap();
            assert_eq!(old.len(), theirs.len() as u64, "premise: as long");
            let (at, bytes) = (source.to_path_buf(), theirs.clone());
            crate::archive::write::once_packed(move || {
                std::fs::write(&at, bytes).unwrap();
                let file = std::fs::File::options().write(true).open(&at).unwrap();
                file.set_modified(old.modified().unwrap()).unwrap();
            });
            let fx = app.cmd_archive("write");
            settle(app, fx);
            assert_refused(app, archive, source, &theirs, name);
        });
    }
}

/// One replaced as the write takes its last look, after a `chmod` made it look
/// inside: what it has open is the old one.
#[test]
fn a_write_whose_archive_is_replaced_under_its_last_look_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    for name in NAMES {
        with_an_edit(name, false, |app, archive, source| {
            let theirs = packed(name, REPLACED[1].1);
            let (at, to) = (source.to_path_buf(), source.to_path_buf());
            let bytes = theirs.clone();
            crate::archive::write::once_packed(move || {
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
            });
            crate::archive::write::once_looked(move || replace(&to, &bytes, true));
            let fx = app.cmd_archive("write");
            settle(app, fx);
            assert_refused(app, archive, source, &theirs, name);
        });
    }
}

/// An archive that was only touched, moved away and back, or given other
/// permissions is the one spyc read, and is written.
#[test]
fn a_write_over_an_archive_with_the_same_bytes_goes_ahead() {
    use std::os::unix::fs::PermissionsExt;
    for name in NAMES {
        with_an_edit(name, false, |app, archive, source| {
            replace(source, &packed(name, OPENED), false);
            std::fs::set_permissions(source, std::fs::Permissions::from_mode(0o600)).unwrap();
            let fx = app.cmd_archive("write");
            settle(app, fx);
            let said = app.flash_text().unwrap_or_default().to_string();
            assert_ne!(
                std::fs::read(source).unwrap(),
                packed(name, OPENED),
                "{said}"
            );
            let mount = app.state.mounts.get(archive).expect("mounted again");
            assert_eq!(mount.journal.counts().badge(), "", "{name}: {said:?}");
        });
    }
}

/// Permissions changed while the write runs change nothing that is in it.
#[test]
fn a_write_whose_archive_is_given_other_permissions_while_it_runs_goes_ahead() {
    use std::os::unix::fs::PermissionsExt;
    for name in NAMES {
        with_an_edit(name, false, |app, archive, source| {
            let at = source.to_path_buf();
            crate::archive::write::once_packed(move || {
                std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600)).unwrap();
            });
            let fx = app.cmd_archive("write");
            settle(app, fx);
            let said = app.flash_text().unwrap_or_default().to_string();
            let mount = app.state.mounts.get(archive).expect("mounted again");
            assert_eq!(mount.journal.counts().badge(), "", "{name}: {said:?}");
        });
    }
}
