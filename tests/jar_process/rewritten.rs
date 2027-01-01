//! An upgrade to a binary whose file was replaced at the same path after it
//! ran, on macOS.
//!
//! macOS keeps a file's code signature with its vnode once the file has run.
//! A file rewritten in place (the same inode, new bytes) can then be killed
//! when it next starts, `SIGKILL (Code Signature Invalid)`; a new file
//! renamed over the path starts. The jar never runs the file it's named: it
//! runs its own copy, a new file written whole and renamed into place
//! (`spyc_jar::store`), so an upgrade to that path again runs the new build
//! either way, and the jar runs on. So does a jar that runs from a store's
//! entry, whose copy is a new entry of that store (#1828).

use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;

use super::upgrade::{assert_program_survives, upgrade_answer};
use super::*;
use crate::fork_lock::{Fork, copy_program, write_file, write_program};

/// How the build at the named path is replaced after it ran.
#[derive(Clone, Copy, Debug)]
enum Replaced {
    /// Its file written over: the same inode, new bytes.
    InPlace,
    /// A new file renamed over the path.
    Renamed,
}

#[test]
fn an_upgrade_to_a_binary_rewritten_in_place_after_it_ran_runs_the_new_build() {
    upgrade_after_its_file_is_replaced(Replaced::InPlace, false);
}

#[test]
fn an_upgrade_to_a_binary_renamed_over_after_it_ran_runs_the_new_build() {
    upgrade_after_its_file_is_replaced(Replaced::Renamed, false);
}

#[test]
fn a_jar_in_a_store_upgraded_to_a_binary_rewritten_in_place_runs_the_new_build() {
    upgrade_after_its_file_is_replaced(Replaced::InPlace, true);
}

#[test]
fn a_jar_in_a_store_upgraded_to_a_binary_renamed_over_runs_the_new_build() {
    upgrade_after_its_file_is_replaced(Replaced::Renamed, true);
}

/// A store with one entry, `started`, holding the build `built`: the store,
/// `0700` as a jar takes no other for one, and the entry's binary.
fn in_a_store(built: &Path) -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let store = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .expect("a store");
    write_file(store.path().join(spyc_jar::store::MARKER), "").expect("the store's marker");
    let entry = store.path().join("started");
    std::fs::create_dir(&entry).expect("an entry");
    let file = entry.join(spyc_jar::store::ENTRY_FILE);
    copy_program(built, &file).expect("copy the jar binary");
    (store, file)
}

/// Upgrade a jar to a binary, run that binary, replace its file with another
/// build as `how` says, and upgrade the jar to the same path again: the jar
/// runs the new build, its program served throughout. With `stored`, the jar
/// starts from a store's entry, and its images are entries of that store.
fn upgrade_after_its_file_is_replaced(how: Replaced, stored: bool) {
    let built = Path::new(env!("CARGO_BIN_EXE_spyc-jar"));
    let store = stored.then(|| in_a_store(built));
    let mut jar = match &store {
        // The shell runs the entry in the place of the binary it is given.
        Some((_, entry)) => {
            let entry = format!("exec '{}' \"$@\"", entry.display());
            Jar::start_after(&entry, &counter())
        }
        None => Jar::start(&[], &counter()),
    };
    let mut owner = jar.connect(Role::Owner);
    owner.send(&Msg::Replay { from: 0 }).expect("replay");
    let mut seen = read_while_it_comes(&mut owner, true, |s| {
        counts(s).last().is_some_and(|n| *n >= 5)
    });
    let dir = jar.dir.path().to_path_buf();
    if stored {
        let fields = describe_within(&jar.socket).expect("the jar describes itself");
        assert!(
            fields.contains(&("build".into(), "started".into())),
            "premise: the jar runs from the store's entry: {fields:?}"
        );
    }
    let images = store.as_ref().map_or_else(
        || dir.join(spyc_jar::store::COPIES),
        |(store, _)| store.path().to_path_buf(),
    );
    let named = dir.join("jar-b");
    copy_program(built, &named).expect("copy the jar binary");
    let first = upgraded_build(&mut owner, &mut seen, &named, "the first upgrade");
    assert!(
        first.starts_with("jar-b."),
        "the first upgrade runs a copy: {first}"
    );
    assert!(ran(&named).success(), "the named binary runs");

    let next = another_build(built, &dir.join("jar-c"));
    let was = std::fs::read(&named).expect("read the named binary");
    assert!(next != was, "the other build's bytes differ");
    let inode = std::fs::metadata(&named)
        .expect("stat the named binary")
        .ino();
    match how {
        Replaced::InPlace => {
            write_file(&named, &next).expect("rewrite the binary in place");
        }
        Replaced::Renamed => {
            let new = dir.join(".jar-b.new");
            write_program(&new, &next).expect("write the new build");
            std::fs::rename(&new, &named).expect("rename the new build over the binary");
        }
    }
    let now = std::fs::metadata(&named)
        .expect("stat the named binary")
        .ino();
    match how {
        Replaced::InPlace => assert_eq!(now, inode, "the file is rewritten in place"),
        Replaced::Renamed => assert_ne!(now, inode, "a new file is at the path"),
    }
    // The image the jar runs from is a file of its own: a copy that shared
    // the named file's inode (a hard link) would hold the new bytes now, as
    // would a link to the path. Checked before the next upgrade, so that
    // such a copy fails here and not on a refusal macOS may give that one.
    let first_image = images.join(&first).join(spyc_jar::store::ENTRY_FILE);
    assert!(
        std::fs::read(&first_image).expect("read the jar's first image") == was,
        "{how:?}: the image the jar runs from keeps its own bytes"
    );
    // What the named file itself comes to when started now, for the record:
    // the upgrade below never starts it.
    let direct = ran(&named);
    eprintln!(
        "{how:?}: {} build-info, started directly: {direct:?}, signal {:?}",
        named.display(),
        direct.signal()
    );

    let before = jar.process.id();
    let second = upgraded_build(
        &mut owner,
        &mut seen,
        &named,
        "the upgrade after the file was replaced",
    );
    assert_ne!(second, first, "the second upgrade runs a copy of its own");
    let image = images.join(&second).join(spyc_jar::store::ENTRY_FILE);
    assert!(
        std::fs::read(&image).expect("read the jar's image") == next,
        "the jar runs the new build"
    );
    assert!(
        std::fs::read(&first_image).expect("read the jar's first image") == was,
        "{how:?}: the image the jar ran before still holds its own bytes"
    );
    assert!(
        jar.process.try_wait().expect("try_wait").is_none(),
        "the jar's process lives on"
    );
    assert_eq!(jar.process.id(), before);
    assert_program_survives(&mut jar, owner, &format!("{how:?}"));
}

/// Upgrade `owner`'s jar to `binary`: the `build` its `upgraded` names. Any
/// other answer, or none, fails the test.
fn upgraded_build(owner: &mut Client, seen: &mut Seen, binary: &Path, what: &str) -> String {
    match upgrade_answer(owner, seen, binary, UPGRADE_AT_MOST) {
        (Some(Msg::Upgraded { build }), _) => build,
        (answer, took) => panic!("{what}: {answer:?} after {took:?}"),
    }
}

/// `from`'s build signed again under another identifier, at `to`: a valid
/// build whose bytes and signature differ, as another build's do. Returns
/// its bytes.
fn another_build(from: &Path, to: &Path) -> Vec<u8> {
    copy_program(from, to).expect("copy the jar binary");
    let signed = Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--sign",
            "-",
            "--identifier",
            "org.spyc.test.rewritten",
        ])
        .arg(to)
        .stdin(Stdio::null())
        .fork_output()
        .expect("run codesign");
    assert!(
        signed.status.success(),
        "codesign: {}",
        String::from_utf8_lossy(&signed.stderr)
    );
    assert!(ran(to).success(), "the other build runs");
    std::fs::read(to).expect("read the other build")
}

/// How `binary build-info` ended.
fn ran(binary: &Path) -> std::process::ExitStatus {
    Command::new(binary)
        .arg("build-info")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .fork_status()
        .expect("start the binary")
}
